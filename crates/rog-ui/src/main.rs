use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use adw::prelude::*;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk4 as gtk;
use ksni::menu::{MenuItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use ksni::{ToolTip, Tray, TrayMethods};
use rog_core::thermal_notifications::ThermalNotificationEngine;
use rog_core::{
    config_path, config_to_toml, dbus_keys, legacy_ui_config_path, load_config, parse_config,
    parse_legacy_ui_config, profile_settings_to_toml, profile_to_toml, validate_config, AppConfig,
    AuthorizationState, BatteryCapacity, BatteryCapacityUnit, BatteryState, CloseBehavior,
    ContractStatus, CpuAccessState, CpuAuthorization, CpuCaps, CpuControlAccess, CpuControlKind,
    CpuCoreTelemetry, CpuPathAccess, CpuTelemetry, DependencyKind, DependencyState,
    DependencyStatus, DeviceCaps, ErrorCategory, FanCaps, FanControlMode, FanCurve, FanCurvePolicy,
    FanCurvePreset, FanCurveReadback, FanDomain, FanInfo, FanMappingConfidence, FanPoint, FanState,
    FanTelemetry, FanWritePolicyDecision, FanWriteSupportState, FeatureAccessState,
    FeatureAvailability, GpuSwitchState, HistoryPoint, HistoryStats, NamedProfile,
    PerformanceProfile, PermissionKind, PermissionState, PermissionStatus, PowerSource,
    PrivilegedCategory, PrivilegedStatus, ProfileSettings, RgbColor, SetupIssue, SetupSeverity,
    SetupStatus, TelemetrySnapshot, ThermalDiagnosticEvent, ThermalHistoryMetric,
    ThermalHistorySnapshot, ThermalHistoryWindow, ThermalSensor, TopProcessMem,
};
use serde::Deserialize;
use tracing::{debug, info, warn};
use zbus::zvariant::{OwnedValue, Value};

mod dbus_decode;
use rog_providers::display;
mod fan_widgets;
mod setup_assistant;
mod shell;
mod shortcuts;
mod storage_ui;
mod theme;
mod tray_lifecycle;
mod widgets;

use fan_widgets::{move_curve_point, CurvePreview, FanRotor, GaugeAccent, RotorStatus, TempGauge};
use shell::NavigationItem;
use storage_ui::{StoragePage, StorageSnapshot};
use tray_lifecycle::{TrayAvailability, TrayWindowLifecycle, WindowEffect};
use widgets::{
    page_container, page_header, page_header_group, HistoryGraph, MetricCard, Sparkline,
};

const DAEMON_DBUS_NAME: &str = "io.github.roghelper.Daemon";
const DAEMON_DBUS_PATH: &str = "/io/github/roghelper/Daemon";
const DAEMON_DBUS_IFACE: &str = "io.github.roghelper.Daemon1";
const APP_BINARY_NAME: &str = "rog-helper-ui";
const APP_ICON_NAME: &str = "rog-helper";
const APP_AUTHORS_FALLBACK: &str = "rog-helper contributors";
const APP_REPOSITORY_FALLBACK_URL: &str = "https://github.com/UdayaSri0/g-helper-linux";
const AUTOSTART_DESKTOP_FILE_NAME: &str = "rog-helper.desktop";
const START_MINIMIZED_ARG: &str = "--minimized-to-tray";
const TRAY_UNAVAILABLE_MESSAGE: &str =
    "System tray unavailable. The main window will remain visible.";
const ICON_RESOURCE_PATH: &str = "/io/github/roghelper/icons";
const ICON_DASHBOARD: &str = "rog-dashboard-symbolic";
const ICON_CPU: &str = "rog-cpu-symbolic";
const ICON_GPU: &str = "rog-gpu-symbolic";
const ICON_BATTERY: &str = "rog-battery-symbolic";
const ICON_RAM: &str = "rog-memory-symbolic";
const ICON_STORAGE: &str = "rog-storage-symbolic";
const ICON_POWER: &str = "rog-power-symbolic";
const ICON_LIGHTING: &str = "rog-lighting-symbolic";
const ICON_FANS: &str = "rog-fan-symbolic";
const ICON_DIAGNOSTICS: &str = "rog-diagnostics-symbolic";
const ICON_SETTINGS: &str = "preferences-system-symbolic";
const ICON_ABOUT: &str = "rog-about-symbolic";

#[zbus::proxy(
    interface = "io.github.roghelper.Daemon1",
    default_service = "io.github.roghelper.Daemon",
    default_path = "/io/github/roghelper/Daemon"
)]
trait Daemon1 {
    fn get_daemon_info(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_configuration(&self) -> zbus::Result<String>;
    fn set_configuration(&self, contents: &str) -> zbus::Result<()>;
    fn reset_configuration(&self) -> zbus::Result<String>;
    fn resume_automation(&self) -> zbus::Result<()>;
    fn list_profiles(&self) -> zbus::Result<Vec<(String, String)>>;
    fn get_profile(&self, id: &str) -> zbus::Result<String>;
    fn create_profile(&self, name: &str, settings_toml: &str) -> zbus::Result<String>;
    fn update_profile(&self, id: &str, profile_toml: &str) -> zbus::Result<()>;
    fn delete_profile(&self, id: &str) -> zbus::Result<()>;
    fn get_caps(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_state(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_telemetry(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_storage_state(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_storage_diagnostics(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn plan_storage_operation(&self, intention_json: &str) -> zbus::Result<String>;
    fn execute_storage_operation(&self, intention_json: &str) -> zbus::Result<String>;
    fn get_cpu_caps(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_cpu_telemetry(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_cpu_diagnostics(&self) -> zbus::Result<String>;
    fn get_setup_assistant_snapshot(&self) -> zbus::Result<String>;

    fn get_setup_status(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_privileged_status(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_fan_caps(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_fan_state(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn get_fan_curves(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn set_fan_auto(&self, fan_id: &str) -> zbus::Result<()>;
    fn set_fan_manual_percent(&self, fan_id: &str, percent: u64) -> zbus::Result<()>;
    fn set_fan_rpm_target(&self, fan_id: &str, rpm: u64) -> zbus::Result<()>;
    fn set_fan_curve(&self, fan_id: &str, curve: HashMap<String, OwnedValue>) -> zbus::Result<()>;
    fn set_fan_sync(&self, enabled: bool) -> zbus::Result<()>;
    fn set_fan_boost(&self, fan_id: &str, percent: u64, duration_seconds: u64) -> zbus::Result<()>;
    fn reset_fans_to_auto(&self) -> zbus::Result<()>;
    fn set_lighting(&self, state: HashMap<String, OwnedValue>) -> zbus::Result<()>;
    fn set_profile(&self, profile: &str) -> zbus::Result<()>;
    fn set_gpu_mode(&self, mode: &str) -> zbus::Result<()>;
    fn set_battery_limit(&self, limit: u64) -> zbus::Result<()>;
    fn set_cpu_turbo(&self, enabled: bool) -> zbus::Result<()>;
    fn set_cpu_power_mode(&self, mode: &str) -> zbus::Result<()>;
    fn set_cpu_governor(&self, governor: &str) -> zbus::Result<()>;
    fn set_cpu_epp(&self, epp: &str) -> zbus::Result<()>;
    fn set_cpu_freq_limits(&self, min_mhz: u64, max_mhz: u64) -> zbus::Result<()>;
    fn set_cpu_core_online(&self, core_id: u64, online: bool) -> zbus::Result<()>;
}

#[derive(Debug, Clone)]
struct AppMetadata {
    binary_name: String,
    version: String,
    license: String,
    authors: String,
    repository_url: Option<String>,
    maintainer_name: String,
    maintainer_url: Option<String>,
    issues_url: Option<String>,
}

impl AppMetadata {
    fn detect() -> Self {
        let repository_url = detect_repository_url();
        let authors = package_authors();
        let maintainer_name = detect_maintainer_name(&authors, repository_url.as_deref());
        let maintainer_url = repository_url
            .as_deref()
            .and_then(github_repo_from_url)
            .map(|(owner, _)| format!("https://github.com/{owner}"));
        let issues_url = repository_url
            .as_deref()
            .and_then(github_repo_from_url)
            .map(|(owner, repo)| format!("https://github.com/{owner}/{repo}/issues"));
        Self {
            binary_name: APP_BINARY_NAME.to_string(),
            version: package_value(env!("CARGO_PKG_VERSION"), "unknown"),
            license: package_value(env!("CARGO_PKG_LICENSE"), "License not configured"),
            authors,
            repository_url,
            maintainer_name,
            maintainer_url,
            issues_url,
        }
    }
}

#[derive(Debug, Clone)]
struct UpdateState {
    latest_version: Option<String>,
    status_text: String,
    last_result_text: String,
    last_checked_unix: Option<i64>,
    release_notes_preview: Option<String>,
    release_notes_full: Option<String>,
    release_page_url: Option<String>,
    update_action_label: String,
    update_action_subtitle: String,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            latest_version: None,
            status_text: "No update check has been performed yet.".to_string(),
            last_result_text:
                "Manual checks use the GitHub Releases API when a repository URL is configured."
                    .to_string(),
            last_checked_unix: None,
            release_notes_preview: None,
            release_notes_full: None,
            release_page_url: None,
            update_action_label: update_action_label().to_string(),
            update_action_subtitle: update_action_subtitle(),
        }
    }
}

#[derive(Debug, Clone)]
struct OpenLinkRequest {
    url: String,
    error_message: String,
}

#[derive(Debug, Clone)]
enum PendingSavedProfileAction {
    Create {
        name: String,
        settings: ProfileSettings,
        reset_creation_draft: bool,
    },
    Update(NamedProfile),
    Delete(String),
}

#[derive(Debug, Clone, PartialEq)]
struct SavedProfileCreationDraft {
    name: String,
    settings: ProfileSettings,
    charge_limit_value: u8,
}

impl Default for SavedProfileCreationDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            settings: ProfileSettings::default(),
            charge_limit_value: 80,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayNavigationTarget {
    Dashboard,
    Cpu,
    Gpu,
    Battery,
    Memory,
    Storage,
    Cooling,
    Lighting,
    Settings,
    Diagnostics,
}

const TRAY_NAVIGATION_TARGETS: [TrayNavigationTarget; 10] = [
    TrayNavigationTarget::Dashboard,
    TrayNavigationTarget::Cpu,
    TrayNavigationTarget::Gpu,
    TrayNavigationTarget::Battery,
    TrayNavigationTarget::Memory,
    TrayNavigationTarget::Storage,
    TrayNavigationTarget::Cooling,
    TrayNavigationTarget::Lighting,
    TrayNavigationTarget::Settings,
    TrayNavigationTarget::Diagnostics,
];

impl TrayNavigationTarget {
    fn id(self) -> &'static str {
        match self {
            Self::Dashboard => "dashboard",
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Battery => "battery",
            Self::Memory => "ram",
            Self::Storage => "storage",
            Self::Cooling => "fans",
            Self::Lighting => "lighting",
            Self::Settings => "settings",
            Self::Diagnostics => "diagnostics",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Battery => "Battery",
            Self::Memory => "Memory",
            Self::Storage => "Storage",
            Self::Cooling => "Cooling",
            Self::Lighting => "Lighting",
            Self::Settings => "Settings",
            Self::Diagnostics => "Diagnostics",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        TRAY_NAVIGATION_TARGETS
            .into_iter()
            .find(|target| target.id() == id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayNavigationRequest {
    Page(TrayNavigationTarget),
    About,
}

fn queue_tray_navigation_request(state: &mut SharedUiState, page_id: &str) -> bool {
    let Some(page) = TrayNavigationTarget::from_id(page_id) else {
        return false;
    };
    state.pending_tray_navigation = Some(TrayNavigationRequest::Page(page));
    state.show_window = true;
    state.tray_window.window_shown();
    true
}

fn queue_tray_about_request(state: &mut SharedUiState) {
    state.pending_tray_navigation = Some(TrayNavigationRequest::About);
    state.show_window = true;
    state.tray_window.window_shown();
}

fn take_tray_navigation_request(state: &mut SharedUiState) -> Option<TrayNavigationRequest> {
    state.pending_tray_navigation.take()
}

fn apply_tray_availability(shared: &Arc<Mutex<SharedUiState>>, availability: TrayAvailability) {
    if let Ok(mut st) = shared.lock() {
        let start_minimized_pending = st.tray_window.start_minimized_pending();
        match st.tray_window.set_availability(availability) {
            WindowEffect::Hide => st.hide_window = true,
            WindowEffect::Restore => {
                st.show_window = true;
                st.pending_toast = Some((TRAY_UNAVAILABLE_MESSAGE.into(), true));
            }
            WindowEffect::None | WindowEffect::Quit => {}
        }
        if start_minimized_pending
            && matches!(
                availability,
                TrayAvailability::WatcherUnavailable
                    | TrayAvailability::HostUnavailable
                    | TrayAvailability::HostDisconnected
                    | TrayAvailability::RegistrationFailed
            )
            && st.pending_toast.is_none()
        {
            st.pending_toast = Some((TRAY_UNAVAILABLE_MESSAGE.into(), true));
        }
        if availability.is_usable()
            && st
                .pending_toast
                .as_ref()
                .is_some_and(|(message, _)| message == TRAY_UNAVAILABLE_MESSAGE)
        {
            st.pending_toast = None;
        }
        st.mark_render_dirty();
    }
}

fn mark_window_interacted(shared: &Arc<Mutex<SharedUiState>>) {
    if let Ok(mut st) = shared.lock() {
        st.tray_window.user_interacted();
    }
}

fn apply_window_effect(window: &impl IsA<gtk::Window>, effect: WindowEffect) {
    let window: &gtk::Window = window.upcast_ref();
    match effect {
        WindowEffect::Hide => window.hide(),
        WindowEffect::Restore => window.present(),
        WindowEffect::None | WindowEffect::Quit => {}
    }
}

fn handle_window_close(
    window: &adw::ApplicationWindow,
    shared: &Arc<Mutex<SharedUiState>>,
    app: &adw::Application,
) -> glib::Propagation {
    let close_effect = shared
        .lock()
        .map(|mut st| {
            let behavior = st.settings.ui.close_behavior;
            let effect = st.tray_window.close(behavior);
            if effect == WindowEffect::Hide {
                st.hide_window = false;
            }
            effect
        })
        .unwrap_or(WindowEffect::Quit);

    match close_effect {
        WindowEffect::Hide => {
            apply_window_effect(window, WindowEffect::Hide);
            if let Ok(mut st) = shared.lock() {
                if !st.settings.ui.close_to_tray_hint_shown {
                    st.settings.ui.close_to_tray_hint_shown = true;
                    st.pending_toast = Some((
                        "rog-helper is still running in the tray.".to_string(),
                        false,
                    ));
                    st.pending_config_save = Some(st.settings.clone());
                }
            }
        }
        WindowEffect::None => {
            if let Ok(mut st) = shared.lock() {
                st.pending_toast = Some((TRAY_UNAVAILABLE_MESSAGE.into(), true));
            }
        }
        WindowEffect::Quit => {
            if let Ok(mut st) = shared.lock() {
                st.quit = true;
            }
            app.quit();
        }
        WindowEffect::Restore => unreachable!("close policy does not request restoration"),
    }
    glib::Propagation::Stop
}

#[derive(Debug)]
struct SharedUiState {
    render_revision: u64,
    telemetry: Option<TelemetrySnapshot>,
    storage: Option<StorageSnapshot>,
    storage_diagnostics: Option<StorageSnapshot>,
    pending_storage_diagnostics: bool,
    cpu: Option<CpuTelemetry>,
    cpu_caps: CpuCaps,
    cpu_usage_history: Vec<f32>,
    cpu_temp_history: Vec<f32>,
    cpu_power_history: Vec<f32>,
    gpu_temp_history: Vec<f32>,
    gpu_usage_history: Vec<f32>,
    memory_usage_history: Vec<f32>,
    caps: DeviceCaps,
    caps_text: String,
    setup_status: SetupStatus,
    setup_assistant_report: String,
    privileged_status: Option<PrivilegedStatus>,
    daemon_identity: DaemonIdentity,
    pending_setup_refresh: bool,
    setup_refreshing: bool,
    pending_daemon_restart: bool,
    daemon_restart_in_progress: bool,
    warnings: Vec<String>,
    profile: Option<String>,
    gpu_mode: Option<String>,
    battery_limit: Option<u8>,
    battery_limit_edit: EditableDraft<u8>,
    keyboard_brightness_edit: EditableDraft<u64>,
    cpu_turbo_edit: EditableDraft<bool>,
    cpu_power_mode_edit: EditableDraft<String>,
    cpu_freq_limits_edit: EditableDraft<(Option<u32>, Option<u32>)>,
    cpu_governor_edit: EditableDraft<String>,
    cpu_epp_edit: EditableDraft<String>,
    profile_edit: EditableDraft<String>,
    gpu_mode_edit: EditableDraft<String>,
    fan_sync_edit: EditableDraft<bool>,
    lighting: Option<LightingInfo>,
    fan_state: FanState,
    pending_profile: Option<String>,
    pending_gpu_mode: Option<String>,
    pending_battery_limit: Option<u8>,
    pending_cpu_actions: Vec<PendingCpuAction>,
    pending_lighting: Option<PendingLighting>,
    lighting_apply_in_progress: bool,
    lighting_apply_success_revision: u64,
    pending_fan_action: Option<PendingFanAction>,
    fan_curve_apply_confirmed: Option<(String, Vec<(u8, u8)>)>,
    lighting_error: Option<String>,
    action_error: Option<String>,
    update_state: UpdateState,
    pending_update_check: bool,
    update_check_in_progress: bool,
    pending_open_link: Option<OpenLinkRequest>,
    pending_toast: Option<(String, bool)>,
    daemon_error: Option<String>,
    settings: AppConfig,
    automation_status: AutomationUiStatus,
    pending_resume_automation: bool,
    display_snapshot: display::DisplaySnapshot,
    display_draft_rate: Option<f64>,
    pending_display_refresh: bool,
    pending_display_apply: Option<f64>,
    display_action_in_progress: bool,
    pending_config_save: Option<AppConfig>,
    pending_config_reset: bool,
    selected_saved_profile_id: Option<String>,
    saved_profile_draft: Option<NamedProfile>,
    saved_profile_charge_limit_value: u8,
    saved_profile_creation_draft: SavedProfileCreationDraft,
    pending_saved_profile_action: Option<PendingSavedProfileAction>,
    saved_profile_action_in_progress: bool,
    tray_window: TrayWindowLifecycle,
    show_window: bool,
    hide_window: bool,
    pending_tray_navigation: Option<TrayNavigationRequest>,
    quit: bool,
}

impl Default for SharedUiState {
    fn default() -> Self {
        Self {
            render_revision: 1,
            telemetry: None,
            storage: None,
            storage_diagnostics: None,
            pending_storage_diagnostics: false,
            cpu: None,
            cpu_caps: CpuCaps::unknown(),
            cpu_usage_history: Vec::new(),
            cpu_temp_history: Vec::new(),
            cpu_power_history: Vec::new(),
            gpu_temp_history: Vec::new(),
            gpu_usage_history: Vec::new(),
            memory_usage_history: Vec::new(),
            caps: DeviceCaps::unknown(),
            caps_text: String::new(),
            setup_status: SetupStatus::unknown(),
            setup_assistant_report: String::new(),
            privileged_status: None,
            daemon_identity: DaemonIdentity::checking(),
            pending_setup_refresh: true,
            setup_refreshing: false,
            pending_daemon_restart: false,
            daemon_restart_in_progress: false,
            warnings: Vec::new(),
            profile: None,
            gpu_mode: None,
            battery_limit: None,
            battery_limit_edit: EditableDraft::default(),
            keyboard_brightness_edit: EditableDraft::default(),
            cpu_turbo_edit: EditableDraft::default(),
            cpu_power_mode_edit: EditableDraft::default(),
            cpu_freq_limits_edit: EditableDraft::default(),
            cpu_governor_edit: EditableDraft::default(),
            cpu_epp_edit: EditableDraft::default(),
            profile_edit: EditableDraft::default(),
            gpu_mode_edit: EditableDraft::default(),
            fan_sync_edit: EditableDraft::default(),
            lighting: None,
            fan_state: FanState::from_fans(Vec::new()),
            pending_profile: None,
            pending_gpu_mode: None,
            pending_battery_limit: None,
            pending_cpu_actions: Vec::new(),
            pending_lighting: None,
            lighting_apply_in_progress: false,
            lighting_apply_success_revision: 0,
            pending_fan_action: None,
            fan_curve_apply_confirmed: None,
            lighting_error: None,
            action_error: None,
            update_state: UpdateState::default(),
            pending_update_check: false,
            update_check_in_progress: false,
            pending_open_link: None,
            pending_toast: None,
            daemon_error: None,
            settings: AppConfig::default(),
            automation_status: AutomationUiStatus::default(),
            pending_resume_automation: false,
            display_snapshot: display::DisplaySnapshot {
                session_type: "unknown".into(),
                backend: "checking".into(),
                internal_output: None,
                current_mode: None,
                current_rate: None,
                supported_rates: Vec::new(),
                reason: "Display capabilities have not been checked yet.".into(),
            },
            display_draft_rate: None,
            pending_display_refresh: true,
            pending_display_apply: None,
            display_action_in_progress: false,
            pending_config_save: None,
            pending_config_reset: false,
            selected_saved_profile_id: None,
            saved_profile_draft: None,
            saved_profile_charge_limit_value: 80,
            saved_profile_creation_draft: SavedProfileCreationDraft::default(),
            pending_saved_profile_action: None,
            saved_profile_action_in_progress: false,
            tray_window: TrayWindowLifecycle::new(false),
            show_window: false,
            hide_window: false,
            pending_tray_navigation: None,
            quit: false,
        }
    }
}

#[derive(Debug, Clone)]
struct AutomationUiStatus {
    state: String,
    explanation: String,
    last_result: String,
    last_transition_ms: Option<u64>,
    last_profile_id: Option<String>,
    pending_profile_id: Option<String>,
    component_results: Vec<String>,
    source_freshness: String,
    retry_status: String,
}

impl Default for AutomationUiStatus {
    fn default() -> Self {
        Self {
            state: "disabled".into(),
            explanation: "Automation is disabled.".into(),
            last_result: "No automatic profile has been applied this session.".into(),
            last_transition_ms: None,
            last_profile_id: None,
            pending_profile_id: None,
            component_results: Vec::new(),
            source_freshness: "unknown".into(),
            retry_status: "not scheduled".into(),
        }
    }
}

fn automation_status_from_dbus(map: &HashMap<String, OwnedValue>) -> AutomationUiStatus {
    let component_results =
        dbus_decode::strings(map, dbus_keys::state::AUTOMATION_COMPONENT_RESULTS).unwrap_or_else(
            || {
                [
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
                ]
                .into_iter()
                .filter_map(|(name, key)| {
                    let component = dbus_decode::nested_map(map, key)?;
                    let state = dbus_decode::string(&component, "state")?;
                    let detail = dbus_decode::string(&component, "detail").unwrap_or_default();
                    Some(format!("{name}: {state} — {detail}"))
                })
                .collect()
            },
        );
    AutomationUiStatus {
        state: dbus_decode::string(map, dbus_keys::state::AUTOMATION_STATE)
            .unwrap_or_else(|| "disabled".into()),
        explanation: dbus_decode::string(map, dbus_keys::state::AUTOMATION_EXPLANATION)
            .unwrap_or_else(|| "Automation status is unavailable.".into()),
        last_result: dbus_decode::string(map, dbus_keys::state::AUTOMATION_LAST_RESULT)
            .unwrap_or_else(|| "No automatic result is available.".into()),
        last_transition_ms: dbus_decode::unsigned(
            map,
            dbus_keys::state::AUTOMATION_LAST_TRANSITION_MS,
        ),
        last_profile_id: dbus_decode::string(map, dbus_keys::state::AUTOMATION_PROFILE_ID),
        pending_profile_id: dbus_decode::string(
            map,
            dbus_keys::state::AUTOMATION_PENDING_PROFILE_ID,
        ),
        component_results,
        source_freshness: dbus_decode::string(map, dbus_keys::state::AUTOMATION_SOURCE_FRESHNESS)
            .unwrap_or_else(|| "unknown".into()),
        retry_status: dbus_decode::string(map, dbus_keys::state::AUTOMATION_RETRY_STATUS)
            .unwrap_or_else(|| "not scheduled".into()),
    }
}

/// Separates daemon-reported values from an edit staged in the UI.
///
/// A report is always retained, but it only replaces the editor when there is
/// no local change (or when it confirms the value currently being applied).
#[derive(Debug, Clone)]
struct EditableDraft<T> {
    reported: Option<T>,
    draft: Option<T>,
    applying: Option<T>,
}

impl<T> Default for EditableDraft<T> {
    fn default() -> Self {
        Self {
            reported: None,
            draft: None,
            applying: None,
        }
    }
}

impl<T: Clone + PartialEq> EditableDraft<T> {
    fn is_dirty(&self) -> bool {
        self.draft != self.reported
    }

    fn update_reported(&mut self, reported: Option<T>) {
        self.reported = reported;
        if self.applying.is_some() && self.applying.as_ref() == self.reported.as_ref() {
            self.applying = None;
            self.draft = self.reported.clone();
        } else if self.draft.is_none() || !self.is_dirty() {
            self.draft = self.reported.clone();
        }
    }

    fn set_user_draft(&mut self, value: T) {
        self.draft = Some(value);
    }

    fn begin_apply(&mut self) -> Option<T> {
        let value = self.draft.clone()?;
        if self.is_dirty() && self.applying.is_none() {
            self.applying = Some(value.clone());
            Some(value)
        } else {
            None
        }
    }

    fn apply_failed(&mut self) {
        self.applying = None;
    }

    fn reset(&mut self) {
        self.applying = None;
        self.draft = self.reported.clone();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DaemonIdentity {
    api_version: Option<u32>,
    package_version: Option<String>,
    build_id: Option<String>,
    connected: bool,
    compatible: bool,
    detail: String,
}

impl DaemonIdentity {
    fn checking() -> Self {
        Self {
            api_version: None,
            package_version: None,
            build_id: None,
            connected: false,
            compatible: false,
            detail: "Checking the session service identity…".to_string(),
        }
    }

    fn legacy(error: &str) -> Self {
        Self {
            api_version: None,
            package_version: None,
            build_id: None,
            connected: true,
            compatible: false,
            detail: format!(
                "The connected session service does not expose this release's identity API ({error})."
            ),
        }
    }

    fn unreachable(error: &str) -> Self {
        Self {
            api_version: None,
            package_version: None,
            build_id: None,
            connected: false,
            compatible: false,
            detail: format!("The session service could not be reached ({error})."),
        }
    }

    fn is_stale(&self) -> bool {
        self.connected && !self.compatible
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstallationHealth {
    Checking,
    Ready,
    StaleDaemon,
    NeedsAttention,
}

fn installation_health(
    daemon: &DaemonIdentity,
    privileged: Option<&PrivilegedStatus>,
) -> InstallationHealth {
    if daemon.detail.starts_with("Checking") || privileged.is_none() {
        return InstallationHealth::Checking;
    }
    if !daemon.compatible {
        return if daemon.is_stale() {
            InstallationHealth::StaleDaemon
        } else {
            InstallationHealth::NeedsAttention
        };
    }
    let privileged = privileged.expect("checked above");
    if privileged.system_bus_connected
        && privileged.privileged_helper_installed
        && privileged.privileged_helper_reachable
        && privileged.privileged_helper_compatible
        && privileged.polkit_available
    {
        InstallationHealth::Ready
    } else {
        InstallationHealth::NeedsAttention
    }
}

impl SharedUiState {
    fn mark_render_dirty(&mut self) {
        self.render_revision = self.render_revision.wrapping_add(1);
    }
}

fn mark_ui_render_dirty(shared: &Arc<Mutex<SharedUiState>>) {
    if let Ok(mut state) = shared.lock() {
        state.mark_render_dirty();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccessUiState {
    Available,
    AvailableWithAdministrator,
    Authorized,
    AuthorizationDenied,
    PhysicalValidationRequired,
    NotRequired,
    ReadOnly,
    BackendMissing,
    PrivilegedHelperMissing,
    UnsupportedHardware,
    UnsafeMapping,
    SetupRequired,
    ExternalServiceRequired,
    Unavailable,
    Checking,
}

impl AccessUiState {
    const fn label(self) -> &'static str {
        match self {
            Self::Available => "Available",
            Self::AvailableWithAdministrator => "Authentication on Apply",
            Self::Authorized => "Authorized",
            Self::AuthorizationDenied => "Authorization denied",
            Self::PhysicalValidationRequired => "Physical validation required",
            Self::NotRequired => "Not required",
            Self::ReadOnly => "Read only",
            Self::BackendMissing => "Backend missing",
            Self::PrivilegedHelperMissing => "Privileged helper missing",
            Self::UnsupportedHardware => "Unsupported hardware",
            Self::UnsafeMapping => "Unverified",
            Self::SetupRequired => "Setup required",
            Self::ExternalServiceRequired => "External service required",
            Self::Unavailable => "Unavailable",
            Self::Checking => "Checking",
        }
    }

    const fn css_class(self) -> &'static str {
        match self {
            Self::Available | Self::Authorized | Self::NotRequired => "status-ok",
            Self::AvailableWithAdministrator
            | Self::ReadOnly
            | Self::PhysicalValidationRequired
            | Self::BackendMissing
            | Self::PrivilegedHelperMissing
            | Self::UnsafeMapping
            | Self::SetupRequired
            | Self::ExternalServiceRequired => "status-warning",
            Self::AuthorizationDenied | Self::Unavailable => "status-error",
            Self::UnsupportedHardware | Self::Checking => "status-info",
        }
    }
}

#[derive(Clone)]
struct SetupAccessRow {
    row: adw::ActionRow,
    value: gtk::Label,
}

#[derive(Clone)]
struct AdministratorAccessRows {
    helper: SetupAccessRow,
    system_bus: SetupAccessRow,
    polkit: SetupAccessRow,
    cpu: SetupAccessRow,
    fans: SetupAccessRow,
    lighting: SetupAccessRow,
    gpu: SetupAccessRow,
    battery: SetupAccessRow,
}

#[derive(Debug, Clone)]
enum PendingCpuAction {
    Turbo(bool),
    PowerMode(String),
    Governor(String),
    Epp(String),
    FreqLimits {
        min_mhz: Option<u32>,
        max_mhz: Option<u32>,
    },
    CoreOnline {
        core_id: u32,
        online: bool,
    },
}

#[derive(Debug, Clone)]
struct LightingInfo {
    backend: String,
    backend_kind: String,
    device: String,
    brightness: u64,
    max_brightness: u64,
    can_set: bool,
    direct_writable: bool,
    privileged_writable: bool,
    authorization_required: bool,
    authorization: String,
    privileged_helper_installed: bool,
    privileged_helper_reachable: bool,
    privileged_helper_compatible: bool,
    polkit_available: bool,
    privileged_lighting_category_available: bool,
    write_path_ready: bool,
    mode: String,
    supports_brightness: bool,
    supports_modes: bool,
    supports_rgb: bool,
    supports_argb: bool,
    supports_zones: bool,
    supports_per_key: bool,
    rgb_hex: Option<String>,
    secondary_rgb_hex: Option<String>,
    supported_modes: Vec<String>,
    supports_speed: bool,
    supported_speeds: Vec<String>,
    speed: Option<String>,
    supported_directions: Vec<String>,
    direction: Option<String>,
    supported_zones: Vec<String>,
    active_zone: Option<String>,
    apply_outcome: Option<String>,
    status: String,
    last_error: Option<String>,
    diagnostics_summary: Option<String>,
    diagnostics_details: Option<String>,
    fallback_reason: Option<String>,
    unavailable_reason: Option<String>,
    permission_warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingLighting {
    brightness: Option<u64>,
    mode: Option<String>,
    rgb_hex: Option<String>,
    secondary_rgb_hex: Option<String>,
    speed: Option<String>,
    direction: Option<String>,
    zone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LightingDraft {
    brightness: u64,
    mode: String,
    rgb_hex: String,
    secondary_rgb_hex: String,
    speed: Option<String>,
    direction: Option<String>,
    zone: Option<String>,
}

fn native_rgb_write_blocked(lighting: &LightingInfo) -> bool {
    lighting.backend_kind == "native-aura-hid"
        && (!lighting_rgb_hardware_supported(lighting) || native_rgb_validation_required(lighting))
}

fn native_rgb_validation_required(lighting: &LightingInfo) -> bool {
    lighting.backend_kind == "native-aura-hid" && lighting.status == "physical_validation_required"
}

fn lighting_rgb_hardware_supported(lighting: &LightingInfo) -> bool {
    lighting.supports_rgb || native_rgb_validation_required(lighting)
}

fn lighting_effect_controls_writable(lighting: &LightingInfo) -> bool {
    lighting.can_set && !native_rgb_write_blocked(lighting)
}

fn lighting_device_control_label(lighting: &LightingInfo) -> &'static str {
    if lighting.backend_kind == "native-aura-hid" && !lighting_rgb_hardware_supported(lighting) {
        "RGB unsupported"
    } else if native_rgb_validation_required(lighting) {
        if lighting.supports_brightness && lighting.can_set {
            "Keyboard brightness only · RGB validation required"
        } else {
            "RGB validation required"
        }
    } else if lighting.authorization_required && lighting.can_set {
        "Available · authentication on Apply"
    } else if lighting.can_set {
        "Available"
    } else {
        "Unavailable"
    }
}

fn battery_limit_backend_description(
    backend: &str,
    direct_write: bool,
    privileged_write: bool,
) -> &'static str {
    match (backend, direct_write, privileged_write) {
        ("power_supply_sysfs", true, _) => {
            "Standard Linux power-supply charge threshold; changes use direct access."
        }
        ("power_supply_sysfs", false, true) => {
            "Standard Linux power-supply charge threshold; administrator authentication is requested on Apply."
        }
        ("power_supply_sysfs", false, false) => {
            "Standard Linux power-supply threshold detected; writes are unavailable."
        }
        ("asusd", _, _) => "Charge-limit changes are provided by the optional asusd service.",
        _ => "Charge-limit control is unavailable on the detected backend.",
    }
}

fn lighting_apply_allowed(
    can_set: bool,
    has_visible_controls: bool,
    dirty: bool,
    valid_hex: bool,
    applying: bool,
    effect_controls_writable: bool,
    brightness_dirty: bool,
) -> bool {
    can_set
        && has_visible_controls
        && dirty
        && valid_hex
        && !applying
        && (effect_controls_writable || brightness_dirty)
}

impl LightingDraft {
    fn from_info(info: &LightingInfo) -> Self {
        Self {
            brightness: info.brightness,
            mode: info.mode.clone(),
            rgb_hex: info
                .rgb_hex
                .clone()
                .unwrap_or_else(|| "#FFFFFF".to_string()),
            secondary_rgb_hex: info
                .secondary_rgb_hex
                .clone()
                .unwrap_or_else(|| "#000000".to_string()),
            speed: info
                .speed
                .clone()
                .or_else(|| info.supported_speeds.first().cloned()),
            direction: info
                .direction
                .clone()
                .or_else(|| info.supported_directions.first().cloned()),
            zone: info
                .active_zone
                .clone()
                .or_else(|| info.supported_zones.first().cloned()),
        }
    }

    fn to_pending(&self, info: &LightingInfo) -> PendingLighting {
        let effect_controls_writable = !native_rgb_write_blocked(info);
        PendingLighting {
            brightness: info.supports_brightness.then_some(self.brightness),
            mode: (effect_controls_writable && info.supports_modes).then_some(self.mode.clone()),
            rgb_hex: (effect_controls_writable
                && info.supports_rgb
                && lighting_mode_supports_primary_colour(&self.mode))
            .then_some(self.rgb_hex.clone()),
            secondary_rgb_hex: (effect_controls_writable
                && info.supports_rgb
                && lighting_mode_supports_secondary_colour(&self.mode))
            .then_some(self.secondary_rgb_hex.clone()),
            speed: (effect_controls_writable
                && info.supports_speed
                && lighting_mode_supports_speed(&self.mode))
            .then(|| self.speed.clone())
            .flatten(),
            direction: (effect_controls_writable && lighting_mode_supports_direction(&self.mode))
                .then(|| self.direction.clone())
                .flatten(),
            zone: (effect_controls_writable && info.supports_zones)
                .then(|| self.zone.clone())
                .flatten(),
        }
    }
}

fn should_sync_lighting_draft(
    baseline: Option<&LightingDraft>,
    draft: Option<&LightingDraft>,
    reported: &LightingDraft,
    identity_changed: bool,
    dashboard_brightness_dirty: bool,
) -> bool {
    dashboard_brightness_dirty
        || identity_changed
        || baseline.is_none()
        || draft == baseline
        || draft.is_some_and(|draft| draft == reported)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LightingControlIdentity {
    backend_kind: String,
    device: String,
    max_brightness: u64,
    supports_brightness: bool,
    supports_modes: bool,
    supports_rgb: bool,
    supported_modes: Vec<String>,
    supported_speeds: Vec<String>,
    supported_directions: Vec<String>,
    supported_zones: Vec<String>,
}

impl From<&LightingInfo> for LightingControlIdentity {
    fn from(info: &LightingInfo) -> Self {
        Self {
            backend_kind: info.backend_kind.clone(),
            device: info.device.clone(),
            max_brightness: info.max_brightness,
            supports_brightness: info.supports_brightness,
            supports_modes: info.supports_modes,
            supports_rgb: info.supports_rgb,
            supported_modes: info.supported_modes.clone(),
            supported_speeds: info.supported_speeds.clone(),
            supported_directions: info.supported_directions.clone(),
            supported_zones: info.supported_zones.clone(),
        }
    }
}

#[derive(Debug, Clone)]
enum PendingFanAction {
    Auto {
        fan_id: String,
    },
    ManualPercent {
        fan_id: String,
        percent: u8,
    },
    Boost {
        fan_id: String,
        duration_seconds: u64,
    },
    Curve {
        fan_id: String,
        points: Vec<(u8, u8)>,
    },
    Sync(bool),
}

#[derive(Clone)]
struct FanVisualSlot {
    root: gtk::Box,
    rotor: FanRotor,
    label: gtk::Label,
    rpm: gtk::Label,
    status: gtk::Label,
}

#[derive(Clone)]
struct FanCardSlot {
    root: gtk::Box,
    rotor: FanRotor,
    title: gtk::Label,
    id: gtk::Label,
    rpm: gtk::Label,
    percent: gtk::Label,
    status: gtk::Label,
    backend: gtk::Label,
    details: gtk::Label,
    warning: gtk::Label,
}

#[derive(Debug, Clone)]
struct DetailRow {
    row: adw::ActionRow,
    value_label: gtk::Label,
}

#[derive(Clone)]
struct DashboardControlTile {
    root: gtk::Box,
    subtitle: gtk::Label,
}

impl DashboardControlTile {
    fn new(title: &str, control: &impl IsA<gtk::Widget>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.add_css_class("dashboard-control-tile");
        root.set_hexpand(true);

        let title = gtk::Label::new(Some(title));
        title.set_xalign(0.0);
        title.add_css_class("dashboard-control-title");

        let subtitle = gtk::Label::new(Some("Checking support…"));
        subtitle.set_xalign(0.0);
        subtitle.set_wrap(true);
        subtitle.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        subtitle.add_css_class("dashboard-control-subtitle");

        root.append(&title);
        root.append(&subtitle);
        root.append(control);

        Self { root, subtitle }
    }

    fn widget(&self) -> &gtk::Box {
        &self.root
    }

    fn set_subtitle(&self, subtitle: &str) {
        self.subtitle.set_text(subtitle);
    }

    fn set_visible(&self, visible: bool) {
        self.root.set_visible(visible);
    }
}

#[derive(Debug)]
struct RogTray {
    shared: Arc<Mutex<SharedUiState>>,
    summary: String,
}

impl Tray for RogTray {
    fn id(&self) -> String {
        "rog-helper".to_string()
    }

    fn title(&self) -> String {
        "rog-helper".to_string()
    }

    fn icon_name(&self) -> String {
        APP_ICON_NAME.to_string()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "rog-helper".to_string(),
            description: self.summary.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        if let Ok(mut st) = self.shared.lock() {
            st.show_window = true;
            st.tray_window.window_shown();
        }
    }

    fn watcher_online(&self) {
        apply_tray_availability(&self.shared, TrayAvailability::RegistrationPending);
    }

    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        apply_tray_availability(
            &self.shared,
            match reason {
                ksni::OfflineReason::No => TrayAvailability::WatcherUnavailable,
                ksni::OfflineReason::Error(_) => TrayAvailability::RegistrationFailed,
                _ => TrayAvailability::RegistrationFailed,
            },
        );
        true
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let summary = if self.summary.is_empty() {
            "rog-helper".to_string()
        } else {
            self.summary.clone()
        };

        let (has_profiles, gpu_available, gpu_modes, current_profile, current_gpu_mode, gpu_hint) =
            self.shared
                .lock()
                .map(|st| {
                    (
                        st.caps.has_profiles,
                        st.caps.gpu_mode_access.is_available(),
                        st.caps.gpu_supported_modes.clone(),
                        st.profile.clone(),
                        st.gpu_mode.clone(),
                        gpu_switch_hint_text(&st.caps, &[]),
                    )
                })
                .unwrap_or((
                    false,
                    false,
                    Vec::new(),
                    None,
                    None,
                    "supergfxd unavailable".to_string(),
                ));

        let profile_selected = current_profile
            .as_deref()
            .map(tray_profile_index_from_text)
            .unwrap_or(1);
        let gpu_selected = current_gpu_mode
            .as_deref()
            .and_then(|mode| gpu_mode_index_in_supported(mode, &gpu_modes))
            .unwrap_or(0);
        let gpu_options = gpu_modes
            .iter()
            .map(|mode| RadioItem {
                label: mode.clone(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let gpu_submenu = if gpu_options.is_empty() {
            vec![StandardItem {
                label: gpu_hint,
                enabled: false,
                ..Default::default()
            }
            .into()]
        } else {
            vec![
                RadioGroup {
                    selected: gpu_selected,
                    select: Box::new(|this: &mut RogTray, index: usize| {
                        if let Ok(mut st) = this.shared.lock() {
                            if let Some(mode) = st.caps.gpu_supported_modes.get(index).cloned() {
                                st.pending_gpu_mode = Some(mode);
                                st.action_error = None;
                            }
                        }
                    }),
                    options: gpu_options,
                }
                .into(),
                StandardItem {
                    label: gpu_hint,
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            ]
        };

        let navigation_submenu = TRAY_NAVIGATION_TARGETS
            .into_iter()
            .map(|target| StandardItem {
                label: target.label().to_string(),
                activate: Box::new(move |this: &mut RogTray| {
                    if let Ok(mut st) = this.shared.lock() {
                        queue_tray_navigation_request(&mut st, target.id());
                    }
                }),
                ..Default::default()
            })
            .map(MenuItem::from)
            .collect();

        vec![
            StandardItem {
                label: summary,
                enabled: false,
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Open Main Window".to_string(),
                activate: Box::new(|this: &mut RogTray| {
                    if let Ok(mut st) = this.shared.lock() {
                        st.show_window = true;
                    }
                }),
                ..Default::default()
            }
            .into(),
            SubMenu {
                label: "Navigate".to_string(),
                submenu: navigation_submenu,
                ..Default::default()
            }
            .into(),
            SubMenu {
                label: "Profile".to_string(),
                enabled: has_profiles,
                submenu: vec![RadioGroup {
                    selected: profile_selected,
                    select: Box::new(|this: &mut RogTray, index: usize| {
                        let profile = match index {
                            0 => "Silent",
                            1 => "Balanced",
                            _ => "Turbo",
                        };
                        if let Ok(mut st) = this.shared.lock() {
                            st.pending_profile = Some(profile.to_string());
                            st.action_error = None;
                        }
                    }),
                    options: vec![
                        RadioItem {
                            label: "Silent".to_string(),
                            ..Default::default()
                        },
                        RadioItem {
                            label: "Balanced".to_string(),
                            ..Default::default()
                        },
                        RadioItem {
                            label: "Turbo".to_string(),
                            ..Default::default()
                        },
                    ],
                }
                .into()],
                ..Default::default()
            }
            .into(),
            SubMenu {
                label: "GPU Mode".to_string(),
                enabled: gpu_available,
                submenu: gpu_submenu,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "About".to_string(),
                activate: Box::new(|this: &mut RogTray| {
                    if let Ok(mut st) = this.shared.lock() {
                        queue_tray_about_request(&mut st);
                    }
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Quit".to_string(),
                activate: Box::new(|this: &mut RogTray| {
                    if let Ok(mut st) = this.shared.lock() {
                        st.quit = true;
                    }
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

fn effective_uid_from_status(status: &str) -> anyhow::Result<u32> {
    status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|uids| uids.split_whitespace().nth(1))
        .and_then(|uid| uid.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("Could not establish desktop user identity"))
}

fn main() -> anyhow::Result<()> {
    let process_status = fs::read_to_string("/proc/self/status")?;
    anyhow::ensure!(
        effective_uid_from_status(&process_status)? != 0,
        "Run ROG Helper as your desktop user. Administrator authentication is requested separately for supported actions."
    );
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,rog_helper=debug".into()),
        )
        .with_target(false)
        .init();

    info!("starting rog-helper-ui");

    let _ = adw::init();
    gio::resources_register_include!("rog-ui.gresource")
        .expect("failed to register rog-ui resources");

    let raw_args = std::env::args().collect::<Vec<_>>();
    let start_minimized_from_cli = raw_args.iter().skip(1).any(|arg| {
        matches!(
            arg.as_str(),
            START_MINIMIZED_ARG | "--background" | "--hidden"
        )
    });
    let app_args = raw_args
        .into_iter()
        .filter(|arg| {
            !matches!(
                arg.as_str(),
                START_MINIMIZED_ARG | "--background" | "--hidden"
            )
        })
        .collect::<Vec<_>>();

    let app = adw::Application::builder()
        .application_id("io.github.roghelper.UI")
        .build();

    let ui_started = std::rc::Rc::new(std::cell::Cell::new(false));
    app.connect_activate(move |app| {
        if ui_started.replace(true) {
            if let Some(window) = app
                .active_window()
                .or_else(|| app.windows().into_iter().next())
            {
                window.present();
            }
            return;
        }

        build_ui(app, start_minimized_from_cli);
    });
    app.run_with_args(&app_args);
    Ok(())
}

fn register_app_icon_paths() {
    let Some(display) = gdk::Display::default() else {
        return;
    };

    let icon_theme = gtk::IconTheme::for_display(&display);
    icon_theme.add_resource_path(ICON_RESOURCE_PATH);

    let mut candidate_paths = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/icons"),
        PathBuf::from("/usr/share/icons"),
        PathBuf::from("/usr/local/share/icons"),
    ];

    if let Some(appdir) = std::env::var_os("APPDIR") {
        candidate_paths.push(PathBuf::from(appdir).join("usr/share/icons"));
    }

    for path in candidate_paths {
        if path.is_dir() {
            icon_theme.add_search_path(path);
        }
    }
}

fn warn_if_fan_icon_missing() {
    let Some(display) = gdk::Display::default() else {
        return;
    };

    let icon_theme = gtk::IconTheme::for_display(&display);

    if !icon_theme.has_icon(ICON_FANS) {
        eprintln!(
            "Warning: rog-fan-symbolic icon was not found. Check crates/rog-ui/assets/icons/hicolor/scalable/actions/rog-fan-symbolic.svg and packaging icon installation."
        );
    }
}

async fn complete_display_apply<F>(
    shared: Arc<Mutex<SharedUiState>>,
    result: Result<display::DisplaySnapshot, String>,
    discover: F,
) where
    F: FnOnce() -> display::DisplaySnapshot + Send + 'static,
{
    let update_draft_rate = result.is_ok();
    let snapshot = match result {
        Ok(snapshot) => snapshot,
        Err(error) => {
            let mut snapshot =
                tokio::task::spawn_blocking(discover)
                    .await
                    .unwrap_or_else(|worker_error| display::DisplaySnapshot {
                        session_type: "unknown".into(),
                        backend: "unavailable".into(),
                        internal_output: None,
                        current_mode: None,
                        current_rate: None,
                        supported_rates: Vec::new(),
                        reason: format!("Display discovery worker failed: {worker_error}"),
                    });
            snapshot.reason = error;
            snapshot
        }
    };

    if let Ok(mut state) = shared.lock() {
        state.display_action_in_progress = false;
        if update_draft_rate {
            state.display_draft_rate = snapshot.current_rate;
        }
        state.display_snapshot = snapshot;
        state.mark_render_dirty();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IssueReportSaveError {
    Cancelled,
    Collector,
    CollectorTimeout,
    Create,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrivateExportFileError {
    Create,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SettingsBackupError {
    Cancelled,
    Serialization(String),
    Create,
    Write,
}

#[derive(Clone, Default)]
struct ExportGate(Rc<std::cell::Cell<bool>>);

impl ExportGate {
    fn start(&self) -> Option<ExportLease> {
        (!self.0.replace(true)).then(|| ExportLease(self.0.clone()))
    }
}

struct ExportLease(Rc<std::cell::Cell<bool>>);

impl Drop for ExportLease {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

struct RestoreExportButton(gtk::Button);

impl Drop for RestoreExportButton {
    fn drop(&mut self) {
        self.0.set_sensitive(true);
    }
}

async fn hold_export_lease<T>(
    lease: ExportLease,
    operation: impl std::future::Future<Output = T>,
) -> T {
    let _lease = lease;
    operation.await
}

async fn collect_issue_report(
    command: &gio::Subprocess,
    timeout: Duration,
) -> Result<String, IssueReportSaveError> {
    let result = glib::future_with_timeout(timeout, command.communicate_utf8_future(None)).await;
    let report = match result {
        Ok(Ok((Some(report), _)))
            if command.is_successful() && report.starts_with("# ROG Helper Issue Report") =>
        {
            report
        }
        Err(_) => {
            command.force_exit();
            let _ = command.wait_future().await;
            return Err(IssueReportSaveError::CollectorTimeout);
        }
        _ => return Err(IssueReportSaveError::Collector),
    };
    Ok(report.to_string())
}

type PrivateExportWriteAllResult =
    Result<(Vec<u8>, usize, Option<glib::Error>), (Vec<u8>, glib::Error)>;

fn classify_private_export_write(
    result: PrivateExportWriteAllResult,
) -> Result<(), PrivateExportFileError> {
    match result {
        Ok((_, _, None)) => Ok(()),
        Ok((_, _, Some(_))) | Err(_) => Err(PrivateExportFileError::Write),
    }
}

async fn write_private_export_stream(
    stream: &gio::OutputStream,
    contents: &[u8],
) -> Result<(), PrivateExportFileError> {
    classify_private_export_write(
        stream
            .write_all_future(contents.to_vec(), glib::Priority::DEFAULT)
            .await,
    )?;
    stream
        .close_future(glib::Priority::DEFAULT)
        .await
        .map_err(|_| PrivateExportFileError::Write)
}

async fn create_private_export_file(
    destination: &gio::File,
    contents: &[u8],
) -> Result<(), PrivateExportFileError> {
    let stream = destination
        .create_future(gio::FileCreateFlags::PRIVATE, glib::Priority::DEFAULT)
        .await
        .map_err(|_| PrivateExportFileError::Create)?;
    write_private_export_stream(stream.upcast_ref(), contents).await
}

async fn save_collected_issue_report(
    destination: Option<&gio::File>,
    report: impl std::future::Future<Output = Result<String, ()>>,
) -> Result<(), IssueReportSaveError> {
    let Some(destination) = destination else {
        return Err(IssueReportSaveError::Cancelled);
    };
    let report = report.await.map_err(|()| IssueReportSaveError::Collector)?;
    create_private_export_file(destination, report.as_bytes())
        .await
        .map_err(|error| match error {
            PrivateExportFileError::Create => IssueReportSaveError::Create,
            PrivateExportFileError::Write => IssueReportSaveError::Write,
        })
}

async fn save_settings_backup(
    destination: Option<&gio::File>,
    config: &AppConfig,
) -> Result<(), SettingsBackupError> {
    let Some(destination) = destination else {
        return Err(SettingsBackupError::Cancelled);
    };
    let contents = config_to_toml(config).map_err(SettingsBackupError::Serialization)?;
    create_private_export_file(destination, contents.as_bytes())
        .await
        .map_err(|error| match error {
            PrivateExportFileError::Create => SettingsBackupError::Create,
            PrivateExportFileError::Write => SettingsBackupError::Write,
        })
}

fn read_persisted_config(path: &Path) -> Result<AppConfig, String> {
    let contents = fs::read_to_string(path)
        .map_err(|error| format!("Could not read the saved configuration: {error}"))?;
    let loaded = parse_config(&contents);
    if loaded.source != rog_core::ConfigSource::File
        || loaded.warnings.iter().any(|warning| {
            !warning.starts_with("Migrated configuration version ")
                && !(warning.starts_with("Configuration version ")
                    && warning.contains("newer than supported version")
                    && warning.contains("unknown fields are preserved"))
        })
    {
        return Err("The saved configuration has invalid fields and was not exported.".into());
    }
    Ok(loaded.config)
}

const SETTINGS_BACKUP_DESCRIPTION: &str = "Exports the saved, persisted application configuration: startup and display preferences, dashboard options, saved control values, automation rules, named profiles, and their fan/lighting settings. Preserved future fields are included as stored and may contain sensitive data; inspect the file before sharing. Exporting does not apply settings. Restore is not supported.";

async fn save_settings_backup_from_chooser(parent: Option<gtk::Window>, status: gtk::Label) {
    status.set_text("Choose a new filename for the settings backup.");
    let Some(parent) = parent else {
        status.set_text("Could not open the save dialog.");
        return;
    };
    let dialog = gtk::FileChooserNative::new(
        Some("Export Settings"),
        Some(&parent),
        gtk::FileChooserAction::Save,
        Some("Save"),
        Some("Cancel"),
    );
    dialog.set_modal(true);
    dialog.set_current_name("rog-helper-settings-backup.toml");
    let response = dialog.run_future().await;
    let destination = (response == gtk::ResponseType::Accept)
        .then(|| dialog.file())
        .flatten();
    dialog.destroy();
    let Some(destination) = destination else {
        status.set_text("Settings backup cancelled.");
        return;
    };

    status.set_text("Reading saved settings…");
    let path = match config_path() {
        Ok(path) => path,
        Err(error) => {
            status.set_text(&format!("Could not locate saved settings: {error}"));
            return;
        }
    };
    let config = match read_persisted_config(&path) {
        Ok(config) => config,
        Err(error) => {
            status.set_text(&format!("Could not read saved settings: {error}"));
            return;
        }
    };
    status.set_text("Writing private backup…");
    match save_settings_backup(Some(&destination), &config).await {
        Ok(()) => status.set_text("Settings backup saved."),
        Err(SettingsBackupError::Cancelled) => status.set_text("Settings backup cancelled."),
        Err(SettingsBackupError::Serialization(error)) => {
            status.set_text(&format!("Could not serialize the settings backup: {error}"));
        }
        Err(SettingsBackupError::Create) => status.set_text(
            "Could not create a new backup file. Choose another filename; existing files are preserved.",
        ),
        Err(SettingsBackupError::Write) => status.set_text(
            "Writing the backup failed; an incomplete new file may remain. Choose a different filename to retry.",
        ),
    }
}

async fn save_issue_report(parent: Option<gtk::Window>, status: gtk::Label) {
    status.set_text("Choose a new filename for the redacted report.");
    let Some(parent) = parent else {
        status.set_text("Could not open the save dialog.");
        return;
    };
    let dialog = gtk::FileChooserNative::new(
        Some("Save redacted diagnostics"),
        Some(&parent),
        gtk::FileChooserAction::Save,
        Some("Save"),
        Some("Cancel"),
    );
    dialog.set_modal(true);
    dialog.set_current_name("g-helper-issue-report.md");
    let response = dialog.run_future().await;
    let destination = (response == gtk::ResponseType::Accept)
        .then(|| dialog.file())
        .flatten();
    dialog.destroy();
    let Some(destination) = destination else {
        status.set_text("Report export cancelled.");
        return;
    };

    let report_command = std::env::current_exe()
        .ok()
        .map(|path| path.with_file_name("rog-helper"));
    let Some(report_command) = report_command else {
        status.set_text("Could not locate the diagnostics collector.");
        return;
    };
    let command = match gio::Subprocess::newv(
        &[
            report_command.as_os_str(),
            std::ffi::OsStr::new("issue-report"),
        ],
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    ) {
        Ok(command) => command,
        Err(_) => {
            status.set_text("Could not start the diagnostics collector.");
            return;
        }
    };
    status.set_text("Collecting redacted report…");
    let report = match collect_issue_report(&command, Duration::from_secs(20)).await {
        Ok(report) => report,
        Err(IssueReportSaveError::CollectorTimeout) => {
            status.set_text("Diagnostics collection timed out; the collector was stopped.");
            return;
        }
        Err(_) => {
            status.set_text("Could not collect the redacted report.");
            return;
        }
    };
    status.set_text("Saving redacted report…");
    match save_collected_issue_report(Some(&destination), std::future::ready(Ok(report))).await {
        Ok(()) => status.set_text("Redacted report saved."),
        Err(IssueReportSaveError::Collector) => {
            status.set_text("Could not collect the redacted report.")
        }
        Err(IssueReportSaveError::CollectorTimeout) => {
            status.set_text("Diagnostics collection timed out; the collector was stopped.")
        }
        Err(IssueReportSaveError::Create) => status.set_text(
            "Could not create a new report file; choose another filename if it already exists.",
        ),
        Err(IssueReportSaveError::Write) => status
            .set_text("The report could not be fully written; an incomplete new file may remain."),
        Err(IssueReportSaveError::Cancelled) => {}
    }
}

struct FanActionRows {
    rows: [adw::ActionRow; 5],
}

const GPU_STATE_GROUP_TITLE: &str = "Dependencies &amp; Telemetry";
const LIFECYCLE_GROUP_TITLE: &str = "Startup &amp; Tray";

fn build_fan_action_rows(
    panel: &gtk::Box,
    fan_mode_combo: &gtk::ComboBoxText,
    fan_sync_switch: &gtk::Switch,
    fan_manual_box: &gtk::Box,
    fans_boost_box: &gtk::Box,
    fans_action_box: &gtk::Box,
) -> FanActionRows {
    let fan_mode_row = adw::ActionRow::builder()
        .title("Mode")
        .subtitle("Auto / BIOS Default is active.")
        .build();
    fan_mode_row.add_suffix(fan_mode_combo);
    fan_mode_row.set_activatable(false);
    let fan_sync_row = adw::ActionRow::builder()
        .title("Sync Fans")
        .subtitle("Use one setting for every controllable fan.")
        .build();
    fan_sync_row.add_suffix(fan_sync_switch);
    fan_sync_row.set_activatable(false);
    let fan_manual_row = adw::ActionRow::builder()
        .title("Manual Speed")
        .subtitle("Manual percentage control is unavailable until a writable backend is detected.")
        .build();
    fan_manual_row.add_suffix(fan_manual_box);
    fan_manual_row.set_activatable(false);
    let fan_boost_row = adw::ActionRow::builder()
        .title("Full Speed Boost")
        .subtitle("Boost is time-limited and restores Auto when the timer ends.")
        .build();
    fan_boost_row.add_suffix(fans_boost_box);
    fan_boost_row.set_activatable(false);
    let fan_auto_row = adw::ActionRow::builder()
        .title("BIOS Default")
        .subtitle("Return controllable fans to firmware/backend automatic mode.")
        .build();
    fan_auto_row.add_suffix(fans_action_box);
    fan_auto_row.set_activatable(false);

    let group = adw::PreferencesGroup::new();
    let rows = [
        fan_mode_row,
        fan_sync_row,
        fan_manual_row,
        fan_boost_row,
        fan_auto_row,
    ];
    for row in &rows {
        group.add(row);
    }
    panel.append(&group);
    FanActionRows { rows }
}

fn build_ui(app: &adw::Application, start_minimized_from_cli: bool) {
    register_app_icon_paths();
    warn_if_fan_icon_missing();

    let app_metadata = AppMetadata::detect();
    let app_settings = load_app_settings();
    let start_hidden = start_minimized_from_cli || app_settings.ui.start_minimized_to_tray;
    let shared = Arc::new(Mutex::new(SharedUiState::default()));
    if let Ok(mut st) = shared.lock() {
        st.update_state = initial_update_state(&app_metadata);
        st.settings = app_settings.clone();
        st.tray_window = TrayWindowLifecycle::new(start_hidden);
        st.selected_saved_profile_id = app_settings
            .profiles
            .first()
            .map(|profile| profile.id.clone());
        st.saved_profile_draft = app_settings.profiles.first().cloned();
        st.saved_profile_charge_limit_value = app_settings
            .profiles
            .first()
            .and_then(|profile| profile.settings.battery_charge_limit)
            .unwrap_or(80);
    }
    spawn_background(shared.clone(), app_metadata.clone());

    theme::install();

    let stack = adw::ViewStack::new();
    stack.set_vexpand(true);
    stack.set_hhomogeneous(false);
    stack.set_vhomogeneous(false);

    let cpu_card = MetricCard::new("CPU");
    let gpu_card = MetricCard::new("GPU");
    let system_card = MetricCard::new("System State");
    let batt_card = MetricCard::new("Battery");
    let power_card = MetricCard::new("Power");
    let fans_card = MetricCard::new("Cooling");
    let memory_card = MetricCard::new("Memory");
    let nvme_card = MetricCard::new("Storage");
    cpu_card.add_css_class("metric-card-primary");
    gpu_card.add_css_class("metric-card-primary");
    system_card.add_css_class("metric-card-primary");
    cpu_card.set_icon_name(ICON_CPU);
    gpu_card.set_icon_name(ICON_GPU);
    system_card.set_icon_name(ICON_DIAGNOSTICS);
    batt_card.set_icon_name(ICON_BATTERY);
    power_card.set_icon_name(ICON_POWER);
    fans_card.set_icon_name(ICON_FANS);
    memory_card.set_icon_name(ICON_RAM);
    nvme_card.set_icon_name(ICON_STORAGE);
    for card in [
        &batt_card,
        &power_card,
        &fans_card,
        &memory_card,
        &nvme_card,
    ] {
        card.add_css_class("metric-card-compact");
        card.add_css_class("dashboard-secondary-card");
        card.set_subtitle_width_chars(22);
    }
    let dashboard_cpu_sparkline = Sparkline::new((0.30, 0.64, 1.0));
    dashboard_cpu_sparkline
        .widget()
        .set_tooltip_text(Some("CPU utilisation over the last 60 seconds"));
    cpu_card.widget().append(dashboard_cpu_sparkline.widget());

    let system_state_details = gtk::Label::new(Some("Controls  —  ·  Setup  —"));
    system_state_details.set_xalign(0.0);
    system_state_details.set_wrap(true);
    system_state_details.add_css_class("dashboard-system-details");
    system_card.widget().append(&system_state_details);
    let system_review_button = gtk::Button::with_label("Review Setup");
    system_review_button.add_css_class("flat");
    system_review_button.set_halign(gtk::Align::Start);
    system_review_button.update_property(&[gtk::accessible::Property::Label(
        "Review Setup and Access status",
    )]);
    {
        let stack = stack.clone();
        system_review_button.connect_clicked(move |_| {
            stack.set_visible_child_name("setup");
        });
    }
    system_card.widget().append(&system_review_button);

    let primary_metrics_grid = gtk::FlowBox::new();
    primary_metrics_grid.set_selection_mode(gtk::SelectionMode::None);
    primary_metrics_grid.set_min_children_per_line(1);
    primary_metrics_grid.set_max_children_per_line(3);
    primary_metrics_grid.set_row_spacing(16);
    primary_metrics_grid.set_column_spacing(16);
    primary_metrics_grid.set_homogeneous(true);
    primary_metrics_grid.insert(
        &dashboard_nav_card(&cpu_card, &stack, "cpu", "Open the CPU page"),
        -1,
    );
    primary_metrics_grid.insert(
        &dashboard_nav_card(&gpu_card, &stack, "gpu", "Open the GPU page"),
        -1,
    );
    primary_metrics_grid.insert(system_card.widget(), -1);

    let secondary_metrics_grid = gtk::FlowBox::new();
    secondary_metrics_grid.set_selection_mode(gtk::SelectionMode::None);
    secondary_metrics_grid.set_min_children_per_line(1);
    secondary_metrics_grid.set_max_children_per_line(5);
    secondary_metrics_grid.set_row_spacing(16);
    secondary_metrics_grid.set_column_spacing(16);
    secondary_metrics_grid.set_homogeneous(true);
    secondary_metrics_grid.insert(
        &dashboard_nav_card(&batt_card, &stack, "battery", "Open the Battery page"),
        -1,
    );
    secondary_metrics_grid.insert(
        &dashboard_nav_card(&fans_card, &stack, "fans", "Open the Cooling page"),
        -1,
    );
    secondary_metrics_grid.insert(
        &dashboard_nav_card(&memory_card, &stack, "ram", "Open the Memory page"),
        -1,
    );
    secondary_metrics_grid.insert(power_card.widget(), -1);
    secondary_metrics_grid.insert(
        &dashboard_nav_card(&nvme_card, &stack, "storage", "Open the Storage page"),
        -1,
    );
    let storage_dashboard_item = secondary_metrics_grid
        .child_at_index(4)
        .expect("storage dashboard card was inserted");
    storage_dashboard_item.set_visible(app_settings.dashboard.show_nvme);

    let current_mode_strip = gtk::Box::new(gtk::Orientation::Vertical, 8);
    current_mode_strip.add_css_class("surface-card");
    current_mode_strip.add_css_class("dashboard-mode-strip");
    let current_mode_title = gtk::Label::new(Some("Current System Mode"));
    current_mode_title.set_xalign(0.0);
    current_mode_title.add_css_class("dashboard-panel-title");
    current_mode_strip.append(&current_mode_title);
    let current_mode_flow = gtk::FlowBox::new();
    current_mode_flow.set_selection_mode(gtk::SelectionMode::None);
    current_mode_flow.set_min_children_per_line(1);
    current_mode_flow.set_max_children_per_line(5);
    current_mode_flow.set_column_spacing(8);
    current_mode_flow.set_row_spacing(8);
    current_mode_flow.set_homogeneous(true);
    let (mode_power_item, mode_power) = dashboard_mode_item("Power");
    let (mode_profile_item, mode_profile) = dashboard_mode_item("Profile");
    let (mode_gpu_item, mode_gpu) = dashboard_mode_item("GPU Mode");
    let (mode_cooling_item, mode_cooling) = dashboard_mode_item("Cooling");
    let (mode_battery_item, mode_battery) = dashboard_mode_item("Battery");
    for item in [
        &mode_power_item,
        &mode_profile_item,
        &mode_gpu_item,
        &mode_cooling_item,
        &mode_battery_item,
    ] {
        current_mode_flow.insert(item, -1);
    }
    current_mode_strip.append(&current_mode_flow);

    let warning_banner = adw::Banner::new("Some controls need attention");
    warning_banner.add_css_class("dashboard-warning");
    warning_banner.set_button_label(Some("Review"));
    warning_banner.set_revealed(false);

    let warning_subtitle = gtk::Label::new(Some(""));
    warning_subtitle.set_xalign(0.0);
    warning_subtitle.set_wrap(true);
    warning_subtitle.add_css_class("dim-label");
    warning_subtitle.set_visible(false);

    let open_diagnostics_button = gtk::Button::with_label("Open Diagnostics");
    open_diagnostics_button.add_css_class("flat");
    open_diagnostics_button.set_halign(gtk::Align::Start);
    open_diagnostics_button.set_visible(false);

    let warning_area = gtk::Box::new(gtk::Orientation::Vertical, 6);
    warning_area.append(&warning_banner);
    warning_area.append(&warning_subtitle);
    warning_area.append(&open_diagnostics_button);
    warning_area.set_visible(false);

    let primary_title = gtk::Label::new(Some("At a Glance"));
    primary_title.set_xalign(0.0);
    primary_title.add_css_class("title-3");

    let secondary_title = gtk::Label::new(Some("System Overview"));
    secondary_title.set_xalign(0.0);
    secondary_title.add_css_class("title-3");

    let control_draft_syncing = std::rc::Rc::new(std::cell::Cell::new(false));
    let profile_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    style_linked_toggle_row(&profile_buttons);
    let profile_quiet = gtk::ToggleButton::with_label("Quiet");
    let profile_balanced = gtk::ToggleButton::with_label("Balanced");
    let profile_turbo = gtk::ToggleButton::with_label("Turbo");
    profile_balanced.set_group(Some(&profile_quiet));
    profile_turbo.set_group(Some(&profile_quiet));
    profile_balanced.set_active(true);
    profile_buttons.append(&profile_quiet);
    profile_buttons.append(&profile_balanced);
    profile_buttons.append(&profile_turbo);

    profile_buttons.set_halign(gtk::Align::Start);
    let profile_row = DashboardControlTile::new("Performance Profile", &profile_buttons);

    {
        let shared = shared.clone();
        let syncing = control_draft_syncing.clone();
        profile_quiet.connect_toggled(move |btn| {
            if syncing.get() || !btn.is_active() {
                return;
            }
            if let Ok(mut st) = shared.lock() {
                st.profile_edit.set_user_draft("Silent".to_string());
                st.pending_profile = Some("Silent".to_string());
                st.action_error = None;
                st.mark_render_dirty();
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = control_draft_syncing.clone();
        profile_balanced.connect_toggled(move |btn| {
            if syncing.get() || !btn.is_active() {
                return;
            }
            if let Ok(mut st) = shared.lock() {
                st.profile_edit.set_user_draft("Balanced".to_string());
                st.pending_profile = Some("Balanced".to_string());
                st.action_error = None;
                st.mark_render_dirty();
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = control_draft_syncing.clone();
        profile_turbo.connect_toggled(move |btn| {
            if syncing.get() || !btn.is_active() {
                return;
            }
            if let Ok(mut st) = shared.lock() {
                st.profile_edit.set_user_draft("Turbo".to_string());
                st.pending_profile = Some("Turbo".to_string());
                st.action_error = None;
                st.mark_render_dirty();
            }
        });
    }

    let gpu_control_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let gpu_mode_dropdown = gtk::DropDown::from_strings(&[]);
    style_dropdown_control(&gpu_mode_dropdown);
    gpu_mode_dropdown.set_sensitive(false);
    let gpu_apply_button = gtk::Button::with_label("Apply");
    style_apply_button(&gpu_apply_button);
    gpu_apply_button.set_size_request(82, -1);
    gpu_apply_button.set_sensitive(false);
    style_inline_control_box(&gpu_control_box);
    gpu_control_box.append(&gpu_mode_dropdown);
    gpu_control_box.append(&gpu_apply_button);
    gpu_control_box.set_halign(gtk::Align::Fill);
    let gpu_mode_row = DashboardControlTile::new("GPU Mode", &gpu_control_box);
    {
        let shared = shared.clone();
        gpu_apply_button.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                if let Some(mode) = st.gpu_mode_edit.begin_apply() {
                    st.pending_gpu_mode = Some(mode);
                }
                st.action_error = None;
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = control_draft_syncing.clone();
        gpu_mode_dropdown.connect_selected_notify(move |dropdown| {
            if syncing.get() {
                return;
            }
            let Some(item) = dropdown.selected_item() else {
                return;
            };
            let Ok(item) = item.downcast::<gtk::StringObject>() else {
                return;
            };
            if let Ok(mut st) = shared.lock() {
                st.gpu_mode_edit.set_user_draft(item.string().to_string());
                st.action_error = None;
                st.mark_render_dirty();
            }
        });
    }

    let battery_edit_syncing = std::rc::Rc::new(std::cell::Cell::new(false));
    let keyboard_brightness_edit_syncing = std::rc::Rc::new(std::cell::Cell::new(false));
    let charge_limit_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let charge_limit_spin = gtk::SpinButton::with_range(50.0, 100.0, 5.0);
    style_spin_control(&charge_limit_spin, 5);
    charge_limit_spin.set_value(80.0);
    charge_limit_spin.set_sensitive(false);
    charge_limit_spin.set_numeric(true);
    let charge_apply_button = gtk::Button::with_label("Apply");
    style_apply_button(&charge_apply_button);
    charge_apply_button.set_size_request(82, -1);
    charge_apply_button.set_sensitive(false);
    let charge_reset_button = gtk::Button::with_label("Reset");
    charge_reset_button.set_sensitive(false);
    style_inline_control_box(&charge_limit_box);
    charge_limit_box.append(&charge_limit_spin);
    charge_limit_box.append(&charge_reset_button);
    charge_limit_box.append(&charge_apply_button);
    charge_limit_box.set_halign(gtk::Align::Start);
    let charge_limit_row = DashboardControlTile::new("Charge Limit", &charge_limit_box);
    {
        let shared = shared.clone();
        charge_apply_button.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                if let Some(limit) = st.battery_limit_edit.begin_apply() {
                    st.pending_battery_limit = Some(limit);
                    st.action_error = None;
                    st.mark_render_dirty();
                }
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = battery_edit_syncing.clone();
        charge_limit_spin.connect_value_changed(move |spin| {
            if !syncing.get() {
                if let Ok(mut st) = shared.lock() {
                    st.battery_limit_edit
                        .set_user_draft(spin.value().round().clamp(50.0, 100.0) as u8);
                    st.mark_render_dirty();
                }
            }
        });
    }
    {
        let shared = shared.clone();
        charge_reset_button.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                st.battery_limit_edit.reset();
                st.mark_render_dirty();
            }
        });
    }

    let kbd_control_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let kbd_brightness_spin = gtk::SpinButton::with_range(0.0, 3.0, 1.0);
    style_spin_control(&kbd_brightness_spin, 4);
    kbd_brightness_spin.set_sensitive(false);
    kbd_brightness_spin.set_numeric(true);
    let kbd_apply_button = gtk::Button::with_label("Apply");
    style_apply_button(&kbd_apply_button);
    kbd_apply_button.set_size_request(82, -1);
    kbd_apply_button.set_sensitive(false);
    let kbd_reset_button = gtk::Button::with_label("Reset");
    kbd_reset_button.set_sensitive(false);
    style_inline_control_box(&kbd_control_box);
    kbd_control_box.append(&kbd_brightness_spin);
    kbd_control_box.append(&kbd_reset_button);
    kbd_control_box.append(&kbd_apply_button);

    kbd_control_box.set_halign(gtk::Align::Start);
    let kbd_backlight_row = DashboardControlTile::new("Keyboard Brightness", &kbd_control_box);

    {
        let shared = shared.clone();
        kbd_apply_button.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                if let Some(desired_brightness) = st.keyboard_brightness_edit.begin_apply() {
                    st.pending_lighting = Some(PendingLighting {
                        brightness: Some(desired_brightness),
                        mode: None,
                        rgb_hex: None,
                        secondary_rgb_hex: None,
                        speed: None,
                        direction: None,
                        zone: None,
                    });
                    st.lighting_error = None;
                    st.mark_render_dirty();
                }
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = keyboard_brightness_edit_syncing.clone();
        kbd_brightness_spin.connect_value_changed(move |spin| {
            if !syncing.get() {
                if let Ok(mut st) = shared.lock() {
                    st.keyboard_brightness_edit
                        .set_user_draft(spin.value().round().max(0.0) as u64);
                    st.mark_render_dirty();
                }
            }
        });
    }
    {
        let shared = shared.clone();
        kbd_reset_button.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                st.keyboard_brightness_edit.reset();
                st.mark_render_dirty();
            }
        });
    }

    let (quick_performance_panel, quick_performance_body) =
        dashboard_panel("Quick Performance", ICON_DASHBOARD);
    quick_performance_panel.add_css_class("dashboard-quick-panel");
    let quick_performance_grid = gtk::FlowBox::new();
    quick_performance_grid.set_selection_mode(gtk::SelectionMode::None);
    quick_performance_grid.set_min_children_per_line(1);
    quick_performance_grid.set_max_children_per_line(2);
    quick_performance_grid.set_row_spacing(10);
    quick_performance_grid.set_column_spacing(10);
    quick_performance_grid.set_homogeneous(true);
    for tile in [
        &profile_row,
        &gpu_mode_row,
        &charge_limit_row,
        &kbd_backlight_row,
    ] {
        quick_performance_grid.insert(tile.widget(), -1);
    }
    quick_performance_body.append(&quick_performance_grid);

    let (cooling_snapshot_panel, cooling_snapshot_body) =
        dashboard_panel("Cooling Snapshot", ICON_FANS);
    cooling_snapshot_panel.add_css_class("dashboard-cooling-panel");
    let thermal_strip = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    thermal_strip.add_css_class("dashboard-thermal-strip");
    thermal_strip.set_homogeneous(true);
    let thermal_cpu = gtk::Label::new(Some("CPU  —"));
    let thermal_gpu = gtk::Label::new(Some("GPU  —"));
    let thermal_nvme = gtk::Label::new(Some("Storage  —"));
    for label in [&thermal_cpu, &thermal_gpu, &thermal_nvme] {
        label.add_css_class("dashboard-thermal-value");
        thermal_strip.append(label);
    }
    cooling_snapshot_body.append(&thermal_strip);
    let cooling_empty_hint = gtk::Label::new(Some("Waiting for fan telemetry…"));
    cooling_empty_hint.set_xalign(0.0);
    cooling_empty_hint.add_css_class("dim-label");
    cooling_snapshot_body.append(&cooling_empty_hint);
    let dashboard_fan_rows = (0..4)
        .map(|_| {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            row.add_css_class("dashboard-fan-row");
            row.set_visible(false);
            let icon = gtk::Image::from_icon_name(ICON_FANS);
            icon.set_pixel_size(15);
            icon.add_css_class("dashboard-fan-icon");
            let title = gtk::Label::new(None);
            title.set_xalign(0.0);
            title.set_hexpand(true);
            let rpm = gtk::Label::new(None);
            rpm.set_xalign(1.0);
            rpm.add_css_class("monospace");
            let state = gtk::Label::new(Some("●"));
            state.add_css_class("dashboard-fan-dot");
            row.append(&icon);
            row.append(&title);
            row.append(&rpm);
            row.append(&state);
            cooling_snapshot_body.append(&row);
            (row, title, rpm, state)
        })
        .collect::<Vec<_>>();

    let cockpit_middle_grid = gtk::FlowBox::new();
    cockpit_middle_grid.set_selection_mode(gtk::SelectionMode::None);
    cockpit_middle_grid.set_min_children_per_line(1);
    cockpit_middle_grid.set_max_children_per_line(2);
    cockpit_middle_grid.set_row_spacing(16);
    cockpit_middle_grid.set_column_spacing(16);
    cockpit_middle_grid.set_homogeneous(false);
    cockpit_middle_grid.insert(&quick_performance_panel, -1);
    cockpit_middle_grid.insert(&cooling_snapshot_panel, -1);

    let (live_performance_panel, live_performance_body) =
        dashboard_panel("Live Performance", ICON_CPU);
    let live_performance_grid = gtk::FlowBox::new();
    live_performance_grid.set_selection_mode(gtk::SelectionMode::None);
    live_performance_grid.set_min_children_per_line(1);
    live_performance_grid.set_max_children_per_line(2);
    live_performance_grid.set_row_spacing(10);
    live_performance_grid.set_column_spacing(10);
    live_performance_grid.set_homogeneous(true);
    let live_cpu_usage_card = MetricCard::new("CPU Usage");
    let live_cpu_temp_card = MetricCard::new("CPU Temperature");
    let live_gpu_temp_card = MetricCard::new("GPU Temperature");
    let live_memory_card = MetricCard::new("Memory Usage");
    let live_cpu_power_card = MetricCard::new("CPU Package Power");
    let live_gpu_usage_card = MetricCard::new("GPU Utilization");
    let live_cpu_usage_sparkline = Sparkline::new((0.30, 0.64, 1.0));
    let live_cpu_temp_sparkline = Sparkline::new((0.24, 0.76, 0.67));
    let live_gpu_temp_sparkline = Sparkline::new((0.68, 0.48, 0.96));
    let live_memory_sparkline = Sparkline::new((0.93, 0.62, 0.25));
    let live_gpu_usage_sparkline = Sparkline::new((0.30, 0.64, 1.0));
    for (card, sparkline) in [
        (&live_cpu_usage_card, &live_cpu_usage_sparkline),
        (&live_cpu_temp_card, &live_cpu_temp_sparkline),
        (&live_gpu_temp_card, &live_gpu_temp_sparkline),
        (&live_memory_card, &live_memory_sparkline),
    ] {
        card.add_css_class("dashboard-trend-card");
        sparkline.widget().set_content_height(42);
        card.widget().append(sparkline.widget());
        live_performance_grid.insert(card.widget(), -1);
    }
    live_cpu_power_card.add_css_class("dashboard-trend-card");
    live_gpu_usage_card.add_css_class("dashboard-trend-card");
    live_gpu_usage_sparkline.widget().set_content_height(42);
    live_gpu_usage_sparkline
        .widget()
        .set_tooltip_text(Some("GPU utilization over the last 60 seconds"));
    live_gpu_usage_sparkline
        .widget()
        .update_property(&[gtk::accessible::Property::Label(
            "GPU utilization over the last 60 seconds",
        )]);
    live_gpu_usage_card
        .widget()
        .append(live_gpu_usage_sparkline.widget());
    live_performance_grid.insert(live_cpu_power_card.widget(), -1);
    live_performance_grid.insert(live_gpu_usage_card.widget(), -1);
    live_performance_body.append(&live_performance_grid);

    let (system_health_panel, system_health_body) =
        dashboard_panel("System Health", ICON_DIAGNOSTICS);
    let (health_daemon_row, health_daemon_indicator, health_daemon) =
        dashboard_status_row("rog-helperd");
    let (health_asusd_row, health_asusd_indicator, health_asusd) = dashboard_status_row("asusd");
    let (health_supergfxd_row, health_supergfxd_indicator, health_supergfxd) =
        dashboard_status_row("supergfxd");
    let (health_cpu_row, health_cpu_indicator, health_cpu) = dashboard_status_row("CPU controls");
    let (health_lighting_row, health_lighting_indicator, health_lighting) =
        dashboard_status_row("Lighting");
    let (health_fans_row, health_fans_indicator, health_fans) = dashboard_status_row("Fan control");
    let (health_warnings_row, health_warnings_indicator, health_warnings) =
        dashboard_status_row("Warnings");
    for row in [
        &health_daemon_row,
        &health_asusd_row,
        &health_supergfxd_row,
        &health_cpu_row,
        &health_lighting_row,
        &health_fans_row,
        &health_warnings_row,
    ] {
        system_health_body.append(row);
    }
    let health_review_button = gtk::Button::with_label("Review Setup");
    health_review_button.add_css_class("suggested-action");
    health_review_button.add_css_class("pill");
    health_review_button.set_halign(gtk::Align::Start);
    health_review_button.update_property(&[gtk::accessible::Property::Label(
        "Review Setup and Access status",
    )]);
    {
        let stack = stack.clone();
        health_review_button.connect_clicked(move |_| {
            stack.set_visible_child_name("setup");
        });
    }
    system_health_body.append(&health_review_button);

    let cockpit_lower_grid = gtk::FlowBox::new();
    cockpit_lower_grid.set_selection_mode(gtk::SelectionMode::None);
    cockpit_lower_grid.set_min_children_per_line(1);
    cockpit_lower_grid.set_max_children_per_line(2);
    cockpit_lower_grid.set_row_spacing(16);
    cockpit_lower_grid.set_column_spacing(16);
    cockpit_lower_grid.set_homogeneous(false);
    cockpit_lower_grid.insert(&live_performance_panel, -1);
    cockpit_lower_grid.insert(&system_health_panel, -1);

    let details_temp_group = adw::PreferencesGroup::builder()
        .title("Temperatures")
        .build();
    let details_fan_group = adw::PreferencesGroup::builder().title("Fans").build();
    let details_endpoints_group = adw::PreferencesGroup::builder().title("Endpoints").build();
    let detail_temp_rows = build_detail_rows(&details_temp_group, 8);
    let detail_fan_rows = std::rc::Rc::new(std::cell::RefCell::new(build_detail_rows(
        &details_fan_group,
        0,
    )));
    let detail_endpoint_rows = build_detail_rows(&details_endpoints_group, 6);

    let details_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
    details_box.append(&details_temp_group);
    details_box.append(&details_fan_group);
    details_box.append(&details_endpoints_group);

    let details_expander = gtk::Expander::new(Some("Advanced Sensor Details"));
    details_expander.set_expanded(false);
    details_expander.set_child(Some(&details_box));

    let status_label = gtk::Label::new(Some(""));
    status_label.set_xalign(0.0);
    status_label.set_wrap(true);
    status_label.add_css_class("dim-label");

    let dash_root = gtk::Box::new(gtk::Orientation::Vertical, 20);
    dash_root.set_margin_top(20);
    dash_root.set_margin_bottom(28);
    dash_root.set_margin_start(24);
    dash_root.set_margin_end(24);
    dash_root.append(&page_header(
        "Dashboard",
        "Live system status and performance controls.",
    ));
    dash_root.append(&warning_area);
    dash_root.append(&primary_title);
    dash_root.append(&primary_metrics_grid);
    dash_root.append(&current_mode_strip);
    dash_root.append(&secondary_title);
    dash_root.append(&secondary_metrics_grid);
    dash_root.append(&cockpit_middle_grid);
    dash_root.append(&cockpit_lower_grid);
    dash_root.append(&details_expander);
    dash_root.append(&status_label);

    let dash = clamped_scroller(&dash_root);

    let cpu_page = page_container();
    cpu_page.append(&page_header_group(
        "CPU",
        "Processor telemetry, performance policy, and capability-gated Linux controls.",
    ));

    let cpu_overview_group = adw::PreferencesGroup::builder().title("Overview").build();
    let cpu_card_temp = MetricCard::new("CPU Temperature");
    let cpu_card_usage = MetricCard::new("CPU Usage");
    let cpu_card_power = MetricCard::new("CPU Package Power");
    let cpu_card_clock = MetricCard::new("Avg Clock");
    let cpu_metrics_grid = gtk::FlowBox::new();
    cpu_metrics_grid.set_selection_mode(gtk::SelectionMode::None);
    cpu_metrics_grid.set_min_children_per_line(1);
    cpu_metrics_grid.set_max_children_per_line(2);
    cpu_metrics_grid.set_row_spacing(12);
    cpu_metrics_grid.set_column_spacing(12);
    cpu_metrics_grid.insert(cpu_card_temp.widget(), -1);
    cpu_metrics_grid.insert(cpu_card_usage.widget(), -1);
    cpu_metrics_grid.insert(cpu_card_power.widget(), -1);
    cpu_metrics_grid.insert(cpu_card_clock.widget(), -1);
    cpu_overview_group.add(&cpu_metrics_grid);
    cpu_page.append(&cpu_overview_group);

    let cpu_history_group = adw::PreferencesGroup::builder()
        .title("Live Telemetry")
        .description("Recent samples cached by the existing one-second telemetry poll.")
        .build();
    let cpu_history_grid = gtk::FlowBox::new();
    cpu_history_grid.set_selection_mode(gtk::SelectionMode::None);
    cpu_history_grid.set_min_children_per_line(1);
    cpu_history_grid.set_max_children_per_line(2);
    cpu_history_grid.set_row_spacing(16);
    cpu_history_grid.set_column_spacing(16);
    cpu_history_grid.set_homogeneous(true);
    let cpu_usage_graph = HistoryGraph::new("CPU Usage", 0.0, 100.0, "%", (0.30, 0.64, 1.0));
    let cpu_temp_graph = HistoryGraph::new("CPU Temperature", 30.0, 90.0, "°C", (0.24, 0.76, 0.67));
    cpu_usage_graph
        .widget()
        .set_tooltip_text(Some("Recent CPU utilisation history."));
    cpu_temp_graph
        .widget()
        .set_tooltip_text(Some("Recent CPU temperature history."));
    cpu_history_grid.insert(cpu_usage_graph.widget(), -1);
    cpu_history_grid.insert(cpu_temp_graph.widget(), -1);
    cpu_history_group.add(&cpu_history_grid);
    cpu_page.append(&cpu_history_group);

    let cpu_banner_group = adw::PreferencesGroup::builder()
        .title("Control Capability")
        .description("Telemetry remains available when policy controls are read-only.")
        .build();
    let cpu_read_only_banner = adw::Banner::new("Some CPU controls are unavailable");
    cpu_read_only_banner.add_css_class("compact-banner");
    cpu_read_only_banner.set_button_label(Some("Review Access"));
    cpu_read_only_banner.set_revealed(false);
    cpu_banner_group.add(&cpu_read_only_banner);
    cpu_page.append(&cpu_banner_group);

    {
        let stack = stack.clone();
        cpu_read_only_banner.connect_button_clicked(move |_| {
            stack.set_visible_child_name("setup");
        });
    }

    let cpu_access_title = gtk::Label::new(Some("CPU Sysfs Access"));
    cpu_access_title.set_xalign(0.0);
    cpu_access_title.add_css_class("heading");

    let cpu_access_report = gtk::TextBuffer::new(None);
    cpu_access_report.set_text("Loading CPU access diagnostics...");
    let cpu_access_report_view = gtk::TextView::with_buffer(&cpu_access_report);
    cpu_access_report_view.set_editable(false);
    cpu_access_report_view.set_cursor_visible(false);
    cpu_access_report_view.set_wrap_mode(gtk::WrapMode::WordChar);
    cpu_access_report_view.add_css_class("monospace");
    let cpu_access_report_scroll = gtk::ScrolledWindow::new();
    cpu_access_report_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    cpu_access_report_scroll.set_min_content_height(160);
    cpu_access_report_scroll.set_child(Some(&cpu_access_report_view));

    let cpu_access_hint = gtk::Label::new(Some(
        "rog-helper does not bundle an automatic privilege escalation path for CPU sysfs writes. Inspect the report below before changing local system policy.",
    ));
    cpu_access_hint.set_xalign(0.0);
    cpu_access_hint.set_wrap(true);
    cpu_access_hint.add_css_class("dim-label");

    let cpu_quick_group = adw::PreferencesGroup::builder()
        .title("Quick Controls")
        .description("Stage common CPU changes here, then apply them together.")
        .build();

    let cpu_turbo_switch = gtk::Switch::new();
    cpu_turbo_switch.set_valign(gtk::Align::Center);
    let cpu_turbo_row = adw::ActionRow::builder()
        .title("Turbo Boost")
        .subtitle("Checking support...")
        .build();
    cpu_turbo_row.add_suffix(&cpu_turbo_switch);
    cpu_turbo_row.set_activatable(false);
    cpu_quick_group.add(&cpu_turbo_row);

    let cpu_power_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    style_linked_toggle_row(&cpu_power_buttons);
    let cpu_power_quiet = gtk::ToggleButton::with_label("Quiet");
    let cpu_power_balanced = gtk::ToggleButton::with_label("Balanced");
    let cpu_power_perf = gtk::ToggleButton::with_label("Performance");
    cpu_power_balanced.set_group(Some(&cpu_power_quiet));
    cpu_power_perf.set_group(Some(&cpu_power_quiet));
    cpu_power_balanced.set_active(true);
    cpu_power_buttons.append(&cpu_power_quiet);
    cpu_power_buttons.append(&cpu_power_balanced);
    cpu_power_buttons.append(&cpu_power_perf);
    let cpu_power_row = adw::ActionRow::builder()
        .title("Power Preset")
        .subtitle("Checking support...")
        .build();
    cpu_power_row.add_suffix(&cpu_power_buttons);
    cpu_power_row.set_activatable(false);
    cpu_quick_group.add(&cpu_power_row);

    let cpu_min_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 400.0, 6000.0, 50.0);
    style_scale_control(&cpu_min_scale);
    cpu_min_scale.set_draw_value(true);
    cpu_min_scale.set_value_pos(gtk::PositionType::Right);
    cpu_min_scale.set_hexpand(true);
    let cpu_min_row = adw::ActionRow::builder()
        .title("Min Frequency Limit")
        .subtitle("Checking support...")
        .build();
    cpu_min_row.add_suffix(&cpu_min_scale);
    cpu_min_row.set_activatable(false);
    cpu_quick_group.add(&cpu_min_row);

    let cpu_max_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 400.0, 6000.0, 50.0);
    style_scale_control(&cpu_max_scale);
    cpu_max_scale.set_draw_value(true);
    cpu_max_scale.set_value_pos(gtk::PositionType::Right);
    cpu_max_scale.set_hexpand(true);
    let cpu_max_row = adw::ActionRow::builder()
        .title("Max Frequency Limit")
        .subtitle("Checking support...")
        .build();
    cpu_max_row.add_suffix(&cpu_max_scale);
    cpu_max_row.set_activatable(false);
    cpu_quick_group.add(&cpu_max_row);

    let cpu_apply_quick = gtk::Button::with_label("Apply");
    style_apply_button(&cpu_apply_quick);
    cpu_apply_quick.add_css_class("suggested-action");
    let cpu_apply_row = adw::ActionRow::builder()
        .title("Apply Quick Controls")
        .subtitle("Turbo, preset, and frequency changes are sent together.")
        .build();
    cpu_apply_row.add_suffix(&cpu_apply_quick);
    cpu_apply_row.set_activatable(false);
    cpu_quick_group.add(&cpu_apply_row);

    {
        let shared = shared.clone();
        let syncing = control_draft_syncing.clone();
        cpu_turbo_switch.connect_state_set(move |_, enabled| {
            if !syncing.get() {
                if let Ok(mut st) = shared.lock() {
                    st.cpu_turbo_edit.set_user_draft(enabled);
                    st.mark_render_dirty();
                }
            }
            glib::Propagation::Proceed
        });
    }
    for (button, mode) in [
        (cpu_power_quiet.clone(), "Quiet"),
        (cpu_power_balanced.clone(), "Balanced"),
        (cpu_power_perf.clone(), "Performance"),
    ] {
        let shared = shared.clone();
        let syncing = control_draft_syncing.clone();
        button.connect_toggled(move |button| {
            if !syncing.get() && button.is_active() {
                if let Ok(mut st) = shared.lock() {
                    st.cpu_power_mode_edit.set_user_draft(mode.to_string());
                    st.mark_render_dirty();
                }
            }
        });
    }
    for scale in [cpu_min_scale.clone(), cpu_max_scale.clone()] {
        let shared = shared.clone();
        let syncing = control_draft_syncing.clone();
        let cpu_min_scale = cpu_min_scale.clone();
        let cpu_max_scale = cpu_max_scale.clone();
        scale.connect_value_changed(move |_| {
            if !syncing.get() {
                if let Ok(mut st) = shared.lock() {
                    st.cpu_freq_limits_edit.set_user_draft((
                        Some(cpu_min_scale.value().round().max(0.0) as u32),
                        Some(cpu_max_scale.value().round().max(0.0) as u32),
                    ));
                    st.mark_render_dirty();
                }
            }
        });
    }

    {
        let shared = shared.clone();
        let cpu_turbo_switch = cpu_turbo_switch.clone();
        let cpu_min_scale = cpu_min_scale.clone();
        let cpu_max_scale = cpu_max_scale.clone();
        let cpu_power_quiet = cpu_power_quiet.clone();
        let cpu_power_balanced = cpu_power_balanced.clone();
        cpu_apply_quick.connect_clicked(move |_| {
            let mut actions = Vec::new();
            let caps = shared
                .lock()
                .ok()
                .map(|st| st.cpu_caps.clone())
                .unwrap_or_else(CpuCaps::unknown);

            if caps.control_actionable(CpuControlKind::Boost) {
                let turbo = shared
                    .lock()
                    .ok()
                    .and_then(|mut st| {
                        let _ = st.cpu_turbo_edit.begin_apply();
                        st.cpu_turbo_edit.draft
                    })
                    .unwrap_or_else(|| cpu_turbo_switch.is_active());
                actions.push(PendingCpuAction::Turbo(turbo));
            }

            let mode = shared
                .lock()
                .ok()
                .and_then(|mut st| {
                    let _ = st.cpu_power_mode_edit.begin_apply();
                    st.cpu_power_mode_edit.draft.clone()
                })
                .unwrap_or_else(|| {
                    if cpu_power_quiet.is_active() {
                        "Quiet".to_string()
                    } else if cpu_power_balanced.is_active() {
                        "Balanced".to_string()
                    } else {
                        "Performance".to_string()
                    }
                });
            if caps.control_actionable(CpuControlKind::PowerMode) {
                actions.push(PendingCpuAction::PowerMode(mode));
            }

            if caps.control_actionable(CpuControlKind::FreqLimits)
                && (caps.has_min_freq_limit || caps.has_max_freq_limit)
            {
                let (draft_min, draft_max) = shared
                    .lock()
                    .ok()
                    .map(|mut st| {
                        let _ = st.cpu_freq_limits_edit.begin_apply();
                        st.cpu_freq_limits_edit.draft.unwrap_or((None, None))
                    })
                    .unwrap_or((None, None));
                let min_mhz = caps.has_min_freq_limit.then_some(
                    draft_min.unwrap_or_else(|| cpu_min_scale.value().round().max(0.0) as u32),
                );
                let max_mhz = caps.has_max_freq_limit.then_some(
                    draft_max.unwrap_or_else(|| cpu_max_scale.value().round().max(0.0) as u32),
                );
                actions.push(PendingCpuAction::FreqLimits { min_mhz, max_mhz });
            }

            if let Ok(mut st) = shared.lock() {
                st.pending_cpu_actions.extend(actions);
                st.action_error = None;
            }
        });
    }
    cpu_page.append(&cpu_quick_group);

    let cpu_policy_group = adw::PreferencesGroup::builder()
        .title("Policy")
        .description("Direct Linux governor and EPP controls for finer tuning.")
        .build();
    let cpu_scaling_driver = pref_value_row(&cpu_policy_group, "Scaling driver", false);
    let cpu_cpu_count = pref_value_row(&cpu_policy_group, "Physical cores", false);
    let cpu_thread_count = pref_value_row(&cpu_policy_group, "Logical threads", false);

    let cpu_governor_combo = gtk::ComboBoxText::new();
    style_combo_control(&cpu_governor_combo);
    cpu_governor_combo.set_sensitive(false);
    let cpu_governor_row = adw::ActionRow::builder()
        .title("Governor")
        .subtitle("Checking support...")
        .build();
    cpu_governor_row.add_suffix(&cpu_governor_combo);
    cpu_governor_row.set_activatable(false);
    cpu_policy_group.add(&cpu_governor_row);

    let cpu_epp_combo = gtk::ComboBoxText::new();
    style_combo_control(&cpu_epp_combo);
    cpu_epp_combo.set_sensitive(false);
    let cpu_epp_row = adw::ActionRow::builder()
        .title("Energy Performance Preference")
        .subtitle("Checking support...")
        .build();
    cpu_epp_row.add_suffix(&cpu_epp_combo);
    cpu_epp_row.set_activatable(false);
    cpu_policy_group.add(&cpu_epp_row);

    let cpu_policy_hint = gtk::Label::new(Some(
        "Lower EPP favors performance; higher EPP favors battery life and lower thermals.",
    ));
    cpu_policy_hint.set_wrap(true);
    cpu_policy_hint.set_xalign(0.0);
    cpu_policy_hint.add_css_class("dim-label");
    cpu_policy_group.add(&cpu_policy_hint);

    let cpu_apply_policy = gtk::Button::with_label("Apply");
    style_apply_button(&cpu_apply_policy);
    let cpu_apply_policy_row = adw::ActionRow::builder()
        .title("Apply Governor / EPP")
        .subtitle("Governor and EPP changes are sent together.")
        .build();
    cpu_apply_policy_row.add_suffix(&cpu_apply_policy);
    cpu_apply_policy_row.set_activatable(false);
    cpu_policy_group.add(&cpu_apply_policy_row);

    for (combo, is_governor) in [
        (cpu_governor_combo.clone(), true),
        (cpu_epp_combo.clone(), false),
    ] {
        let shared = shared.clone();
        let syncing = control_draft_syncing.clone();
        combo.connect_changed(move |combo| {
            if syncing.get() {
                return;
            }
            let Some(value) = combo.active_id() else {
                return;
            };
            if let Ok(mut st) = shared.lock() {
                if is_governor {
                    st.cpu_governor_edit.set_user_draft(value.to_string());
                } else {
                    st.cpu_epp_edit.set_user_draft(value.to_string());
                }
                st.mark_render_dirty();
            }
        });
    }

    {
        let shared = shared.clone();
        let cpu_governor_combo = cpu_governor_combo.clone();
        let cpu_epp_combo = cpu_epp_combo.clone();
        cpu_apply_policy.connect_clicked(move |_| {
            let caps = shared
                .lock()
                .ok()
                .map(|st| st.cpu_caps.clone())
                .unwrap_or_else(CpuCaps::unknown);
            if let Ok(mut st) = shared.lock() {
                if caps.control_actionable(CpuControlKind::Governor) {
                    let gov = st
                        .cpu_governor_edit
                        .begin_apply()
                        .or_else(|| st.cpu_governor_edit.draft.clone());
                    if let Some(gov) =
                        gov.or_else(|| cpu_governor_combo.active_id().map(|v| v.to_string()))
                    {
                        st.pending_cpu_actions.push(PendingCpuAction::Governor(gov));
                    }
                }
                if caps.control_actionable(CpuControlKind::Epp) {
                    let epp = st
                        .cpu_epp_edit
                        .begin_apply()
                        .or_else(|| st.cpu_epp_edit.draft.clone());
                    if let Some(epp) =
                        epp.or_else(|| cpu_epp_combo.active_id().map(|v| v.to_string()))
                    {
                        st.pending_cpu_actions.push(PendingCpuAction::Epp(epp));
                    }
                }
                st.action_error = None;
            }
        });
    }

    cpu_page.append(&cpu_policy_group);

    let cpu_per_core_group = adw::PreferencesGroup::builder()
        .title("Logical CPUs / Threads")
        .description(
            "Scrollable table of logical CPUs showing topology, policy id, online state, usage, and current frequency limits.",
        )
        .build();
    let cpu_per_core_buffer = gtk::TextBuffer::new(None);
    cpu_per_core_buffer.set_text("Loading logical CPUs / threads...");
    let cpu_per_core_view = gtk::TextView::with_buffer(&cpu_per_core_buffer);
    cpu_per_core_view.set_editable(false);
    cpu_per_core_view.set_cursor_visible(false);
    cpu_per_core_view.set_wrap_mode(gtk::WrapMode::None);
    cpu_per_core_view.add_css_class("monospace");
    let cpu_per_core_scroll = gtk::ScrolledWindow::new();
    cpu_per_core_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    cpu_per_core_scroll.set_min_content_height(320);
    cpu_per_core_scroll.set_child(Some(&cpu_per_core_view));
    cpu_per_core_group.add(&cpu_per_core_scroll);
    cpu_page.append(&cpu_per_core_group);

    let cpu_adv_group = adw::PreferencesGroup::builder()
        .title("Advanced &amp; Access")
        .build();
    let cpu_advanced_expander = gtk::Expander::new(Some("Logical CPU Toggles and Access Details"));
    cpu_advanced_expander.set_expanded(false);
    let cpu_adv_box = gtk::Box::new(gtk::Orientation::Vertical, 8);

    let cpu_core_toggle_title = gtk::Label::new(Some("Logical CPU Online / Offline"));
    cpu_core_toggle_title.set_xalign(0.0);
    cpu_core_toggle_title.add_css_class("heading");
    let cpu_core_toggle_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    cpu_adv_box.append(&cpu_core_toggle_title);
    cpu_adv_box.append(&cpu_core_toggle_box);

    cpu_adv_box.append(&cpu_access_title);
    cpu_adv_box.append(&cpu_access_hint);
    cpu_adv_box.append(&cpu_access_report_scroll);

    let cpu_copy_diag = gtk::Button::with_label("Copy CPU details");
    style_apply_button(&cpu_copy_diag);
    {
        let shared = shared.clone();
        cpu_copy_diag.connect_clicked(move |_| {
            let Some(display) = gtk::gdk::Display::default() else {
                return;
            };
            let text = shared
                .lock()
                .ok()
                .map(|st| cpu_diagnostics_text(&st.cpu_caps, st.cpu.as_ref()))
                .unwrap_or_else(|| "CPU diagnostics unavailable".to_string());
            display.clipboard().set_text(&text);
        });
    }
    cpu_adv_box.append(&cpu_copy_diag);

    cpu_advanced_expander.set_child(Some(&cpu_adv_box));
    cpu_adv_group.add(&cpu_advanced_expander);
    cpu_page.append(&cpu_adv_group);

    let cpu_view = clamped_scroller(&cpu_page);

    let battery_page = page_container();
    battery_page.append(&page_header_group(
        "Battery",
        "Charge state, power flow, battery health, and charging protection.",
    ));

    let battery_hero_group = adw::PreferencesGroup::builder()
        .title("Battery Overview")
        .build();
    let battery_hero_card = MetricCard::new("Current Charge");
    battery_hero_card.add_css_class("metric-card-primary");
    let battery_progress = gtk::ProgressBar::new();
    battery_progress.add_css_class("battery-progress");
    battery_progress.set_show_text(false);
    battery_hero_card.widget().append(&battery_progress);
    battery_hero_group.add(battery_hero_card.widget());
    battery_page.append(&battery_hero_group);

    let battery_charge_group = adw::PreferencesGroup::builder()
        .title("Charging Protection")
        .description("Checking the detected charge-limit backend…")
        .build();
    let battery_charge_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let battery_charge_spin = gtk::SpinButton::with_range(50.0, 100.0, 5.0);
    style_spin_control(&battery_charge_spin, 5);
    battery_charge_spin.set_value(80.0);
    battery_charge_spin.set_sensitive(false);
    battery_charge_spin.set_numeric(true);
    let battery_charge_apply = gtk::Button::with_label("Apply");
    style_apply_button(&battery_charge_apply);
    battery_charge_apply.set_sensitive(false);
    let battery_charge_reset = gtk::Button::with_label("Reset");
    battery_charge_reset.set_sensitive(false);
    style_inline_control_box(&battery_charge_box);
    battery_charge_box.append(&battery_charge_spin);
    battery_charge_box.append(&battery_charge_reset);
    battery_charge_box.append(&battery_charge_apply);
    let battery_charge_row = adw::ActionRow::builder()
        .title("Charge Limit")
        .subtitle("Checking support...")
        .build();
    battery_charge_row.add_suffix(&battery_charge_box);
    battery_charge_row.set_activatable(false);
    battery_charge_group.add(&battery_charge_row);
    battery_page.append(&battery_charge_group);
    {
        let shared = shared.clone();
        battery_charge_apply.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                if let Some(limit) = st.battery_limit_edit.begin_apply() {
                    st.pending_battery_limit = Some(limit);
                    st.action_error = None;
                    st.mark_render_dirty();
                }
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = battery_edit_syncing.clone();
        battery_charge_spin.connect_value_changed(move |spin| {
            if !syncing.get() {
                if let Ok(mut st) = shared.lock() {
                    st.battery_limit_edit
                        .set_user_draft(spin.value().round().clamp(50.0, 100.0) as u8);
                    st.mark_render_dirty();
                }
            }
        });
    }
    {
        let shared = shared.clone();
        battery_charge_reset.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                st.battery_limit_edit.reset();
                st.mark_render_dirty();
            }
        });
    }

    let battery_metrics_group = adw::PreferencesGroup::builder()
        .title("Battery Details")
        .description("Live values reported by the existing battery provider.")
        .build();
    let battery_metrics = gtk::FlowBox::new();
    battery_metrics.set_selection_mode(gtk::SelectionMode::None);
    battery_metrics.set_min_children_per_line(2);
    battery_metrics.set_max_children_per_line(5);
    battery_metrics.set_row_spacing(10);
    battery_metrics.set_column_spacing(10);
    battery_metrics.set_homogeneous(true);
    let battery_health_card = MetricCard::new("Health");
    let battery_cycles_card = MetricCard::new("Cycles");
    let battery_power_card = MetricCard::new("Power");
    let battery_time_card = MetricCard::new("Time");
    let battery_source_card = MetricCard::new("Source");
    let battery_design_capacity_card = MetricCard::new("Design Capacity");
    let battery_full_capacity_card = MetricCard::new("Full-Charge Capacity");
    for card in [
        &battery_health_card,
        &battery_cycles_card,
        &battery_power_card,
        &battery_time_card,
        &battery_source_card,
        &battery_design_capacity_card,
        &battery_full_capacity_card,
    ] {
        card.add_css_class("metric-card-compact");
        battery_metrics.insert(card.widget(), -1);
    }
    battery_metrics_group.add(&battery_metrics);
    battery_page.append(&battery_metrics_group);

    let battery = clamped_scroller(&battery_page);

    let ram_page = page_container();
    ram_page.append(&page_header_group(
        "Memory",
        "Physical memory, swap pressure, and the processes using the most RAM.",
    ));
    let memory_hero_group = adw::PreferencesGroup::builder()
        .title("Memory Overview")
        .build();
    let memory_hero_card = MetricCard::new("Physical Memory");
    memory_hero_card.add_css_class("metric-card-primary");
    let memory_progress = gtk::ProgressBar::new();
    memory_progress.add_css_class("memory-progress");
    memory_progress.set_show_text(false);
    memory_hero_card.widget().append(&memory_progress);
    memory_hero_group.add(memory_hero_card.widget());
    ram_page.append(&memory_hero_group);

    let memory_quick_group = adw::PreferencesGroup::builder()
        .title("At a Glance")
        .build();
    let memory_quick_grid = gtk::FlowBox::new();
    memory_quick_grid.set_selection_mode(gtk::SelectionMode::None);
    memory_quick_grid.set_min_children_per_line(2);
    memory_quick_grid.set_max_children_per_line(4);
    memory_quick_grid.set_row_spacing(10);
    memory_quick_grid.set_column_spacing(10);
    memory_quick_grid.set_homogeneous(true);
    let memory_cache_card = MetricCard::new("Cache");
    let memory_shared_card = MetricCard::new("Shared");
    let memory_buffers_card = MetricCard::new("Buffers");
    let memory_swap_card = MetricCard::new("Swap");
    for card in [
        &memory_cache_card,
        &memory_shared_card,
        &memory_buffers_card,
        &memory_swap_card,
    ] {
        card.add_css_class("metric-card-compact");
        memory_quick_grid.insert(card.widget(), -1);
    }
    memory_quick_group.add(&memory_quick_grid);
    ram_page.append(&memory_quick_group);

    let ram_group_core = adw::PreferencesGroup::builder()
        .title("Memory Details")
        .description("Values are read from procfs when available.")
        .build();
    let ram_total = pref_value_row(&ram_group_core, "Total RAM", false);
    let ram_used = pref_value_row(&ram_group_core, "Used RAM", false);
    let ram_avail = pref_value_row(&ram_group_core, "Available", false);
    let ram_free = pref_value_row(&ram_group_core, "Free", false);
    let ram_cached = pref_value_row(&ram_group_core, "Cached", false);
    let ram_buffers = pref_value_row(&ram_group_core, "Buffers", false);
    let ram_shared = pref_value_row(&ram_group_core, "Shared", false);
    let ram_anon = pref_value_row(&ram_group_core, "App/Anon", false);

    let ram_group_swap = adw::PreferencesGroup::builder().title("Swap").build();
    let ram_swap_total = pref_value_row(&ram_group_swap, "Swap Total", false);
    let ram_swap_used = pref_value_row(&ram_group_swap, "Swap Used", false);
    let ram_swap_free = pref_value_row(&ram_group_swap, "Swap Free", false);
    let ram_swap_in = pref_value_row(&ram_group_swap, "Swap In", false);
    let ram_swap_out = pref_value_row(&ram_group_swap, "Swap Out", false);
    let ram_zram = pref_value_row(&ram_group_swap, "zram", false);
    let ram_zswap = pref_value_row(&ram_group_swap, "zswap", false);
    let ram_details_box = gtk::Box::new(gtk::Orientation::Vertical, 16);
    ram_details_box.append(&ram_group_core);
    ram_details_box.append(&ram_group_swap);
    let ram_details_expander = gtk::Expander::new(Some("Memory & swap details"));
    ram_details_expander.set_expanded(false);
    ram_details_expander.set_child(Some(&ram_details_box));
    let ram_details_container = adw::PreferencesGroup::new();
    ram_details_container.add(&ram_details_expander);
    ram_page.append(&ram_details_container);

    let ram_group_pressure = adw::PreferencesGroup::builder()
        .title("Memory Pressure (PSI)")
        .build();
    let ram_psi_some = pref_value_row(&ram_group_pressure, "some (10/60/300)", true);
    let ram_psi_full = pref_value_row(&ram_group_pressure, "full (10/60/300)", true);

    let ram_group_adv = adw::PreferencesGroup::builder()
        .title("Advanced Breakdown")
        .build();
    let ram_active = pref_value_row(&ram_group_adv, "Active", false);
    let ram_inactive = pref_value_row(&ram_group_adv, "Inactive", false);
    let ram_slab = pref_value_row(&ram_group_adv, "Slab", false);
    let ram_sreclaim = pref_value_row(&ram_group_adv, "SReclaimable", false);
    let ram_sunreclaim = pref_value_row(&ram_group_adv, "SUnreclaim", false);
    let ram_mapped = pref_value_row(&ram_group_adv, "Mapped", false);
    let ram_dirty = pref_value_row(&ram_group_adv, "Dirty", false);
    let ram_writeback = pref_value_row(&ram_group_adv, "Writeback", false);
    let ram_pagetables = pref_value_row(&ram_group_adv, "PageTables", false);
    let ram_kernelstack = pref_value_row(&ram_group_adv, "KernelStack", false);
    let ram_advanced_box = gtk::Box::new(gtk::Orientation::Vertical, 16);
    ram_advanced_box.append(&ram_group_pressure);
    ram_advanced_box.append(&ram_group_adv);
    let ram_advanced_expander = gtk::Expander::new(Some("Kernel Memory & Pressure Details"));
    ram_advanced_expander.set_expanded(false);
    ram_advanced_expander.set_child(Some(&ram_advanced_box));
    let ram_advanced_container = adw::PreferencesGroup::builder()
        .title("Advanced")
        .description("Detailed kernel counters for troubleshooting.")
        .build();
    ram_advanced_container.add(&ram_advanced_expander);
    ram_page.append(&ram_advanced_container);

    let copy_top_button = gtk::Button::with_label("Copy");
    let ram_group_top = adw::PreferencesGroup::builder()
        .title("Top Memory Users")
        .description("Sorted by RSS (top 10).")
        .header_suffix(&copy_top_button)
        .build();
    let process_header = gtk::Grid::new();
    process_header.set_column_spacing(12);
    process_header.add_css_class("process-header");
    for (column, title) in ["Process", "PID", "User", "RAM", "Swap"].iter().enumerate() {
        let label = gtk::Label::new(Some(title));
        label.set_xalign(if column == 0 { 0.0 } else { 1.0 });
        label.set_hexpand(column == 0);
        process_header.attach(&label, column as i32, 0, 1, 1);
    }
    ram_group_top.add(&process_header);
    let mut ram_top_rows: Vec<(gtk::Grid, [gtk::Label; 5])> = Vec::new();
    for _ in 0..10 {
        let row = gtk::Grid::new();
        row.set_column_spacing(12);
        row.add_css_class("process-row");
        let labels = std::array::from_fn(|column| {
            let label = gtk::Label::new(None);
            label.set_xalign(if column == 0 { 0.0 } else { 1.0 });
            label.set_hexpand(column == 0);
            label.set_ellipsize(if column == 0 {
                gtk::pango::EllipsizeMode::End
            } else {
                gtk::pango::EllipsizeMode::None
            });
            label.set_tooltip_text(Some(
                "Memory use reported by the existing telemetry provider",
            ));
            row.attach(&label, column as i32, 0, 1, 1);
            label
        });
        ram_group_top.add(&row);
        ram_top_rows.push((row, labels));
    }
    ram_page.append(&ram_group_top);

    {
        let shared = shared.clone();
        copy_top_button.connect_clicked(move |_| {
            let Some(display) = gtk::gdk::Display::default() else {
                return;
            };
            let text = shared
                .lock()
                .ok()
                .and_then(|st| st.telemetry.clone())
                .and_then(|t| {
                    if let Some(txt) = t.mem_top_processes {
                        return Some(txt);
                    }
                    t.mem_top_processes_rows
                        .as_deref()
                        .map(format_top_processes_text)
                })
                .unwrap_or_else(|| "Top processes: (n/a)".to_string());
            display.clipboard().set_text(&text);
        });
    }

    let ram = clamped_scroller(&ram_page);

    let gpu_page = page_container();
    gpu_page.append(&page_header_group(
        "GPU",
        "Graphics mode, thermal state, and ASUS performance profile.",
    ));

    let gpu_overview_group = adw::PreferencesGroup::builder().title("Overview").build();
    let gpu_page_temp_card = MetricCard::new("GPU Temperature");
    gpu_page_temp_card.add_css_class("metric-card-primary");
    let gpu_page_usage_card = MetricCard::new("GPU Utilisation");
    let gpu_page_vram_card = MetricCard::new("VRAM");
    let gpu_page_power_card = MetricCard::new("GPU Power");
    let gpu_page_mode_card = MetricCard::new("GPU Mode");
    let gpu_page_profile_card = MetricCard::new("Performance Profile");
    let gpu_overview_grid = gtk::FlowBox::new();
    gpu_overview_grid.set_selection_mode(gtk::SelectionMode::None);
    gpu_overview_grid.set_min_children_per_line(1);
    gpu_overview_grid.set_max_children_per_line(3);
    gpu_overview_grid.set_row_spacing(16);
    gpu_overview_grid.set_column_spacing(16);
    gpu_overview_grid.set_homogeneous(true);
    gpu_overview_grid.insert(gpu_page_temp_card.widget(), -1);
    gpu_overview_grid.insert(gpu_page_usage_card.widget(), -1);
    gpu_overview_grid.insert(gpu_page_vram_card.widget(), -1);
    gpu_overview_grid.insert(gpu_page_power_card.widget(), -1);
    gpu_overview_grid.insert(gpu_page_mode_card.widget(), -1);
    gpu_overview_grid.insert(gpu_page_profile_card.widget(), -1);
    gpu_overview_group.add(&gpu_overview_grid);
    gpu_page.append(&gpu_overview_group);

    let gpu_history_group = adw::PreferencesGroup::builder()
        .title("Live Telemetry")
        .description(
            "Recent real samples; NVIDIA metrics are refreshed every three seconds by the daemon.",
        )
        .build();
    let gpu_history_grid = gtk::FlowBox::new();
    gpu_history_grid.set_selection_mode(gtk::SelectionMode::None);
    gpu_history_grid.set_min_children_per_line(1);
    gpu_history_grid.set_max_children_per_line(2);
    gpu_history_grid.set_row_spacing(16);
    gpu_history_grid.set_column_spacing(16);
    gpu_history_grid.set_homogeneous(true);
    let gpu_usage_graph = HistoryGraph::new("GPU Utilisation", 0.0, 100.0, "%", (0.30, 0.64, 1.0));
    let gpu_temp_graph = HistoryGraph::new("GPU Temperature", 30.0, 95.0, "°C", (0.68, 0.48, 0.96));
    gpu_history_grid.insert(gpu_usage_graph.widget(), -1);
    gpu_history_grid.insert(gpu_temp_graph.widget(), -1);
    gpu_history_group.add(&gpu_history_grid);
    gpu_history_group.set_visible(false);
    gpu_page.append(&gpu_history_group);

    let gpu_clocks_group = adw::PreferencesGroup::builder()
        .title("Clocks")
        .description("Current read-only clocks reported by the selected telemetry GPU.")
        .build();
    let gpu_page_core_clock = pref_value_row(&gpu_clocks_group, "Core", false);
    let gpu_page_memory_clock = pref_value_row(&gpu_clocks_group, "Memory", false);
    gpu_page_core_clock.set_text("Unavailable");
    gpu_page_memory_clock.set_text("Unavailable");
    gpu_page.append(&gpu_clocks_group);

    let gpu_state_group = adw::PreferencesGroup::builder()
        .title(GPU_STATE_GROUP_TITLE)
        .description(
            "Telemetry remains independent when optional ASUS control services are absent.",
        )
        .build();
    let gpu_page_current_profile = pref_value_row(&gpu_state_group, "asusd · Profiles", false);
    let gpu_page_current_mode = pref_value_row(&gpu_state_group, "supergfxd · GPU Modes", false);
    let gpu_page_switch_hint = pref_value_row(&gpu_state_group, "Switch Hint", false);
    let gpu_page_telemetry_provider = pref_value_row(&gpu_state_group, "NVIDIA Telemetry", false);
    let gpu_thermal_throttling = pref_value_row(&gpu_state_group, "Thermal throttling", false);
    gpu_thermal_throttling.set_text("Unavailable · no supported driver source");
    gpu_page_current_profile.set_text("Checking support...");
    gpu_page_current_mode.set_text("Checking support...");
    gpu_page_switch_hint.set_text("Checking support...");
    gpu_page_telemetry_provider.set_text("Checking provider...");
    gpu_page.append(&gpu_state_group);

    let gpu_controls_group = adw::PreferencesGroup::builder()
        .title("Controls")
        .description("Unavailable selectors refer to the single dependency summary above.")
        .build();

    let gpu_page_profile_combo = gtk::ComboBoxText::new();
    style_combo_control(&gpu_page_profile_combo);
    for label in ["Silent", "Balanced", "Turbo"] {
        gpu_page_profile_combo.append(Some(label), label);
    }
    gpu_page_profile_combo.set_active_id(Some("Balanced"));
    gpu_page_profile_combo.set_sensitive(false);
    let gpu_page_profile_apply = gtk::Button::with_label("Apply");
    style_apply_button(&gpu_page_profile_apply);
    gpu_page_profile_apply.set_sensitive(false);
    let gpu_page_profile_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    style_inline_control_box(&gpu_page_profile_box);
    gpu_page_profile_box.append(&gpu_page_profile_combo);
    gpu_page_profile_box.append(&gpu_page_profile_apply);
    let gpu_page_profile_row = adw::ActionRow::builder()
        .title("Performance Profile")
        .subtitle("Checking support...")
        .build();
    gpu_page_profile_row.add_suffix(&gpu_page_profile_box);
    gpu_page_profile_row.set_activatable(false);
    gpu_controls_group.add(&gpu_page_profile_row);

    {
        let shared = shared.clone();
        gpu_page_profile_apply.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                if let Some(profile) = st.profile_edit.begin_apply() {
                    st.pending_profile = Some(profile);
                }
                st.action_error = None;
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = control_draft_syncing.clone();
        gpu_page_profile_combo.connect_changed(move |combo| {
            if syncing.get() {
                return;
            }
            let Some(profile) = combo.active_id() else {
                return;
            };
            if let Ok(mut st) = shared.lock() {
                st.profile_edit.set_user_draft(profile.to_string());
                st.action_error = None;
                st.mark_render_dirty();
            }
        });
    }

    let gpu_page_mode_combo = gtk::ComboBoxText::new();
    style_combo_control(&gpu_page_mode_combo);
    gpu_page_mode_combo.set_sensitive(false);
    let gpu_page_mode_apply = gtk::Button::with_label("Apply");
    style_apply_button(&gpu_page_mode_apply);
    gpu_page_mode_apply.set_sensitive(false);
    let gpu_page_mode_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    style_inline_control_box(&gpu_page_mode_box);
    gpu_page_mode_box.append(&gpu_page_mode_combo);
    gpu_page_mode_box.append(&gpu_page_mode_apply);
    let gpu_page_mode_row = adw::ActionRow::builder()
        .title("GPU Mode")
        .subtitle("Checking support...")
        .build();
    gpu_page_mode_row.add_suffix(&gpu_page_mode_box);
    gpu_page_mode_row.set_activatable(false);
    gpu_controls_group.add(&gpu_page_mode_row);

    {
        let shared = shared.clone();
        gpu_page_mode_apply.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                if let Some(mode) = st.gpu_mode_edit.begin_apply() {
                    st.pending_gpu_mode = Some(mode);
                }
                st.action_error = None;
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = control_draft_syncing.clone();
        gpu_page_mode_combo.connect_changed(move |combo| {
            if syncing.get() {
                return;
            }
            let Some(mode) = combo.active_id() else {
                return;
            };
            if let Ok(mut st) = shared.lock() {
                st.gpu_mode_edit.set_user_draft(mode.to_string());
                st.action_error = None;
                st.mark_render_dirty();
            }
        });
    }

    gpu_page.append(&gpu_controls_group);

    let gpu_status_group = adw::PreferencesGroup::builder()
        .title("Recent Action")
        .description(
            "One summary is shown here instead of repeating dependency messages per control.",
        )
        .build();
    let gpu_page_last_action = pref_value_row(&gpu_status_group, "Summary", false);
    gpu_page_last_action.set_text("Checking support...");
    gpu_page.append(&gpu_status_group);

    let gpu = clamped_scroller(&gpu_page);

    let setup_root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    setup_root.set_margin_top(24);
    setup_root.set_margin_bottom(32);
    setup_root.set_margin_start(24);
    setup_root.set_margin_end(24);
    setup_root.append(&page_header(
        "Setup & Access",
        "Understand which services, permissions, or hardware capabilities affect controls.",
    ));

    let guided_setup = setup_assistant::SetupAssistant::new(
        app_settings.ui.setup_assistant_completed,
        {
            let shared = shared.clone();
            move || {
                if let Ok(mut state) = shared.lock() {
                    state.pending_setup_refresh = true;
                    state.setup_refreshing = true;
                    state.mark_render_dirty();
                }
            }
        },
        {
            let shared = shared.clone();
            move || {
                if let Ok(mut state) = shared.lock() {
                    state.settings.ui.setup_assistant_completed = true;
                    state.pending_config_save = Some(state.settings.clone());
                    state.pending_toast = Some((
                        "Saving assistant preference. Remaining issues are shown below."
                            .to_string(),
                        false,
                    ));
                    state.mark_render_dirty();
                }
            }
        },
    );
    setup_root.append(&guided_setup.widget);

    let setup_safety_banner = adw::Banner::new(
        "Checks are read-only. rog-helper never runs sudo, changes permissions, or installs packages.",
    );
    setup_safety_banner.add_css_class("compact-banner");
    setup_safety_banner.set_revealed(true);
    setup_root.append(&setup_safety_banner);

    let setup_installation_group = adw::PreferencesGroup::builder()
        .title("Installation")
        .description(
            "Core package and service health; optional providers are reported separately below.",
        )
        .build();
    let (setup_installation_row, setup_installation_value) =
        setup_pref_row(&setup_installation_group, "System Integration");
    setup_root.append(&setup_installation_group);

    let setup_session_group = adw::PreferencesGroup::builder()
        .title("Session Daemon")
        .description("The unprivileged session service used by the desktop application.")
        .build();
    let (setup_daemon_row, setup_daemon_value) =
        setup_pref_row(&setup_session_group, "rog-helperd");
    let restart_daemon_button = gtk::Button::with_label("Restart Service");
    restart_daemon_button.set_tooltip_text(Some(
        "Restart rog-helperd in this user session and reconnect through D-Bus activation.",
    ));
    restart_daemon_button.set_visible(false);
    setup_daemon_row.add_suffix(&restart_daemon_button);
    {
        let shared = shared.clone();
        restart_daemon_button.connect_clicked(move |button| {
            button.set_sensitive(false);
            if let Ok(mut state) = shared.lock() {
                if state.daemon_identity.is_stale() {
                    state.pending_daemon_restart = true;
                    state.daemon_restart_in_progress = true;
                    state.mark_render_dirty();
                }
            }
        });
    }
    setup_root.append(&setup_session_group);

    let setup_administrator_group = adw::PreferencesGroup::builder()
        .title("Administrator Access")
        .description(
            "Authorization is requested per operation. Opening this page never starts authentication.",
        )
        .build();
    let administrator_access_rows = AdministratorAccessRows {
        helper: setup_access_row(&setup_administrator_group, "Privileged helper"),
        system_bus: setup_access_row(&setup_administrator_group, "System DBus"),
        polkit: setup_access_row(&setup_administrator_group, "PolicyKit"),
        cpu: setup_access_row(&setup_administrator_group, "CPU privileged controls"),
        fans: setup_access_row(&setup_administrator_group, "Fan privileged controls"),
        lighting: setup_access_row(&setup_administrator_group, "Lighting privileged controls"),
        gpu: setup_access_row(&setup_administrator_group, "GPU switching"),
        battery: setup_access_row(&setup_administrator_group, "Battery limit"),
    };
    setup_root.append(&setup_administrator_group);

    let setup_services_group = adw::PreferencesGroup::builder()
        .title("Optional Providers")
        .description("These integrations enable particular features; a missing optional provider does not make the ROG Helper installation unhealthy.")
        .build();
    let (setup_asusd_row, setup_asusd_value) = setup_pref_row(&setup_services_group, "asusd");
    let (setup_supergfxd_row, setup_supergfxd_value) =
        setup_pref_row(&setup_services_group, "supergfxd");
    let (setup_upower_row, setup_upower_value) = setup_pref_row(&setup_services_group, "UPower");
    let (setup_nvidia_row, setup_nvidia_value) =
        setup_pref_row(&setup_services_group, "nvidia-smi");
    setup_root.append(&setup_services_group);

    let setup_permissions_group = adw::PreferencesGroup::builder()
        .title("Permissions")
        .description("Detected device paths are shown only in Advanced details below.")
        .build();
    let (setup_cpu_row, setup_cpu_value) =
        setup_pref_row(&setup_permissions_group, "CPU policy writes");
    let (setup_lighting_row, setup_lighting_value) =
        setup_pref_row(&setup_permissions_group, "Keyboard brightness writes");
    let (setup_fans_row, setup_fans_value) =
        setup_pref_row(&setup_permissions_group, "Fan controls");
    setup_root.append(&setup_permissions_group);

    let setup_hardware_group = adw::PreferencesGroup::builder()
        .title("Hardware Support")
        .description(
            "Unsupported hardware remains visible and is not presented as a permission problem.",
        )
        .build();
    let (setup_profiles_row, setup_profiles_value) =
        setup_pref_row(&setup_hardware_group, "Performance profiles");
    let (setup_charge_row, setup_charge_value) =
        setup_pref_row(&setup_hardware_group, "Battery charge limit");
    let (setup_gpu_row, setup_gpu_value) =
        setup_pref_row(&setup_hardware_group, "GPU mode switching");
    let (setup_kbd_support_row, setup_kbd_support_value) =
        setup_pref_row(&setup_hardware_group, "Keyboard lighting");
    let (setup_rgb_support_row, setup_rgb_support_value) =
        setup_pref_row(&setup_hardware_group, "Keyboard RGB writes");
    let (setup_aura_hid_row, setup_aura_hid_value) =
        setup_pref_row(&setup_hardware_group, "Aura HID");
    let (setup_lighting_service_row, setup_lighting_service_value) =
        setup_pref_row(&setup_hardware_group, "Privileged lighting service");
    let (setup_rgb_writes_row, setup_rgb_writes_value) =
        setup_pref_row(&setup_hardware_group, "RGB writes");
    let (setup_fan_support_row, setup_fan_support_value) =
        setup_pref_row(&setup_hardware_group, "Fan telemetry and control");
    setup_root.append(&setup_hardware_group);

    let setup_issues_group = adw::PreferencesGroup::builder()
        .title("Recommended Next Steps")
        .build();
    let setup_issues_row = adw::ActionRow::builder()
        .title("Checking setup readiness…")
        .subtitle("Refresh checks to verify services and permissions again.")
        .build();
    setup_issues_row.set_activatable(false);
    setup_issues_group.add(&setup_issues_row);
    setup_root.append(&setup_issues_group);

    let refresh_setup_button = gtk::Button::with_label("Recheck Installation");
    refresh_setup_button.add_css_class("suggested-action");
    {
        let shared = shared.clone();
        refresh_setup_button.connect_clicked(move |button| {
            button.set_sensitive(false);
            if let Ok(mut state) = shared.lock() {
                state.pending_setup_refresh = true;
                state.setup_refreshing = true;
                state.mark_render_dirty();
            }
        });
    }
    let copy_setup_button = gtk::Button::with_label("Copy setup diagnostics");
    {
        let shared = shared.clone();
        copy_setup_button.connect_clicked(move |_| {
            let text = shared
                .lock()
                .map(|state| state.setup_status.to_report_text(true))
                .unwrap_or_default();
            if let Some(display) = gtk::gdk::Display::default() {
                display.clipboard().set_text(&text);
            }
        });
    }
    let copy_privilege_button = gtk::Button::with_label("Copy privilege diagnostics");
    {
        let shared = shared.clone();
        copy_privilege_button.connect_clicked(move |_| {
            let text = shared
                .lock()
                .map(|state| {
                    privilege_diagnostics_text(
                        state.privileged_status.as_ref(),
                        &state.cpu_caps,
                        &state.fan_state,
                        state.lighting.as_ref(),
                        &state.caps,
                    )
                })
                .unwrap_or_else(|_| "Privilege diagnostics unavailable".to_string());
            if let Some(display) = gtk::gdk::Display::default() {
                display.clipboard().set_text(&text);
            }
        });
    }
    let setup_open_diagnostics = gtk::Button::with_label("Open full Diagnostics");
    {
        let stack = stack.clone();
        setup_open_diagnostics.connect_clicked(move |_| {
            stack.set_visible_child_name("diagnostics");
        });
    }
    let setup_actions = gtk::FlowBox::new();
    setup_actions.set_selection_mode(gtk::SelectionMode::None);
    setup_actions.set_min_children_per_line(1);
    setup_actions.set_max_children_per_line(2);
    setup_actions.set_column_spacing(8);
    setup_actions.set_row_spacing(8);
    setup_actions.set_homogeneous(false);
    setup_actions.set_halign(gtk::Align::Start);
    setup_actions.insert(&refresh_setup_button, -1);
    setup_actions.insert(&copy_setup_button, -1);
    setup_actions.insert(&copy_privilege_button, -1);
    setup_actions.insert(&setup_open_diagnostics, -1);
    setup_root.append(&setup_actions);

    let setup_advanced_buffer = gtk::TextBuffer::new(None);
    setup_advanced_buffer.set_text("Run setup checks to load technical evidence.");
    let setup_advanced_view = gtk::TextView::with_buffer(&setup_advanced_buffer);
    setup_advanced_view.set_editable(false);
    setup_advanced_view.set_cursor_visible(false);
    setup_advanced_view.set_wrap_mode(gtk::WrapMode::WordChar);
    setup_advanced_view.add_css_class("monospace");
    let setup_advanced_scroller = gtk::ScrolledWindow::new();
    setup_advanced_scroller.set_min_content_height(280);
    setup_advanced_scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    setup_advanced_scroller.set_child(Some(&setup_advanced_view));
    let setup_advanced_expander = gtk::Expander::new(Some("Advanced details"));
    setup_advanced_expander.set_expanded(false);
    setup_advanced_expander.set_child(Some(&setup_advanced_scroller));
    setup_root.append(&setup_advanced_expander);
    let setup = clamped_scroller(&setup_root);

    let diag_buffer = gtk::TextBuffer::new(None);
    diag_buffer.set_text("Loading diagnostics...");
    let diag_view = gtk::TextView::with_buffer(&diag_buffer);
    diag_view.set_editable(false);
    diag_view.set_cursor_visible(false);
    diag_view.set_wrap_mode(gtk::WrapMode::WordChar);
    diag_view.add_css_class("monospace");

    let diag_scroller = gtk::ScrolledWindow::new();
    diag_scroller.set_min_content_height(320);
    diag_scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    diag_scroller.set_child(Some(&diag_view));

    let copy_diag_button = gtk::Button::with_label("Copy diagnostics");
    {
        let shared = shared.clone();
        copy_diag_button.connect_clicked(move |_| {
            let text = shared
                .lock()
                .map(|st| {
                    format!(
                        "{}\n\n{}",
                        st.caps_text,
                        privilege_diagnostics_text(
                            st.privileged_status.as_ref(),
                            &st.cpu_caps,
                            &st.fan_state,
                            st.lighting.as_ref(),
                            &st.caps,
                        )
                    )
                })
                .unwrap_or_default();
            let Some(display) = gtk::gdk::Display::default() else {
                return;
            };
            display.clipboard().set_text(&text);
        });
    }

    let save_diag_button = gtk::Button::with_label("Save redacted report…");
    let save_diag_status = gtk::Label::new(None);
    save_diag_status.set_xalign(1.0);
    {
        let gate = ExportGate::default();
        let button = save_diag_button.downgrade();
        let app = app.clone();
        let status = save_diag_status.clone();
        save_diag_button.connect_clicked(move |_| {
            let Some(button) = button.upgrade() else {
                return;
            };
            let Some(lease) = gate.start() else {
                return;
            };
            button.set_sensitive(false);
            let app = app.clone();
            let status = status.clone();
            let button_restore = RestoreExportButton(button);
            glib::MainContext::default().spawn_local(async move {
                let _button_restore = button_restore;
                hold_export_lease(lease, save_issue_report(app.active_window(), status)).await;
            });
        });
    }

    let diag_root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    diag_root.set_margin_top(24);
    diag_root.set_margin_bottom(32);
    diag_root.set_margin_start(24);
    diag_root.set_margin_end(24);
    diag_root.append(&page_header(
        "Diagnostics",
        "Services, capabilities, permissions, sensor endpoints, and troubleshooting details.",
    ));
    let diag_setup_button = gtk::Button::with_label("Open Setup & Access");
    diag_setup_button.add_css_class("suggested-action");
    diag_setup_button.set_halign(gtk::Align::Start);
    {
        let stack = stack.clone();
        diag_setup_button.connect_clicked(move |_| {
            stack.set_visible_child_name("setup");
        });
    }
    diag_root.append(&diag_setup_button);
    diag_root.append(&save_diag_button);
    diag_root.append(&save_diag_status);
    let diag_overview = gtk::FlowBox::new();
    diag_overview.set_selection_mode(gtk::SelectionMode::None);
    diag_overview.set_min_children_per_line(1);
    diag_overview.set_max_children_per_line(3);
    diag_overview.set_row_spacing(16);
    diag_overview.set_column_spacing(16);
    diag_overview.set_homogeneous(true);
    let diag_daemon_card = MetricCard::new("Session Daemon");
    let diag_capabilities_card = MetricCard::new("Available Controls");
    let diag_warnings_card = MetricCard::new("Warnings");
    diag_overview.insert(diag_daemon_card.widget(), -1);
    diag_overview.insert(diag_capabilities_card.widget(), -1);
    diag_overview.insert(diag_warnings_card.widget(), -1);
    diag_root.append(&diag_overview);

    let diag_services_group = adw::PreferencesGroup::builder().title("Services").build();
    let diag_service_daemon = pref_value_row(&diag_services_group, "rog-helperd", false);
    let diag_service_asusd = pref_value_row(&diag_services_group, "asusd", false);
    let diag_service_supergfxd = pref_value_row(&diag_services_group, "supergfxd", false);
    let diag_service_nvidia = pref_value_row(&diag_services_group, "nvidia-smi", false);
    diag_root.append(&diag_services_group);

    let diag_capabilities_group = adw::PreferencesGroup::builder()
        .title("Capabilities")
        .build();
    let diag_capability_profiles =
        pref_value_row(&diag_capabilities_group, "Performance profiles", false);
    let diag_capability_gpu = pref_value_row(&diag_capabilities_group, "GPU modes", false);
    let diag_capability_charge = pref_value_row(&diag_capabilities_group, "Charge limit", false);
    let diag_capability_lighting =
        pref_value_row(&diag_capabilities_group, "Keyboard lighting", false);
    diag_root.append(&diag_capabilities_group);

    let diag_permissions_group = adw::PreferencesGroup::builder()
        .title("Permissions")
        .build();
    let diag_permission_cpu = pref_value_row(&diag_permissions_group, "CPU controls", false);
    let diag_permission_lighting =
        pref_value_row(&diag_permissions_group, "Keyboard lighting", false);
    let diag_permission_fans = pref_value_row(&diag_permissions_group, "Fan control", false);
    diag_root.append(&diag_permissions_group);

    let diag_sensors_group = adw::PreferencesGroup::builder().title("Sensors").build();
    let diag_sensor_cpu = pref_value_row(&diag_sensors_group, "CPU temperature", false);
    let diag_sensor_gpu = pref_value_row(&diag_sensors_group, "GPU temperature", false);
    let diag_sensor_fans = pref_value_row(&diag_sensors_group, "Fan RPM", false);
    let diag_sensor_battery = pref_value_row(&diag_sensors_group, "Battery", false);
    diag_root.append(&diag_sensors_group);

    let diag_warning_group = adw::PreferencesGroup::builder().title("Warnings").build();
    let diag_warning_summary = pref_value_row(&diag_warning_group, "Current summary", false);
    diag_root.append(&diag_warning_group);

    let diag_report_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    copy_diag_button.set_halign(gtk::Align::End);
    save_diag_button.set_halign(gtk::Align::End);
    diag_report_box.append(&copy_diag_button);
    diag_report_box.append(&diag_scroller);
    let diag_report_expander = gtk::Expander::new(Some("Raw technical report"));
    diag_report_expander.set_expanded(false);
    diag_report_expander.set_child(Some(&diag_report_box));
    let diag_report_group = adw::PreferencesGroup::builder()
        .description("Expand for the complete copyable daemon and provider report.")
        .build();
    diag_report_group.add(&diag_report_expander);
    diag_root.append(&diag_report_group);

    let diag = clamped_scroller(&diag_root);

    let settings_page = page_container();
    settings_page.append(&page_header_group(
        "Settings",
        "Application behavior, dashboard layout, remembered controls, and reset options.",
    ));

    let about_page = page_container();
    about_page.append(&page_header_group(
        "About",
        "Application identity, runtime information, updates, and project links.",
    ));

    let about_identity = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    about_identity.add_css_class("surface-card");
    about_identity.add_css_class("about-identity");
    let about_icon = gtk::Image::from_icon_name(APP_ICON_NAME);
    about_icon.set_pixel_size(64);
    about_icon.add_css_class("about-icon");
    let about_identity_text = gtk::Box::new(gtk::Orientation::Vertical, 4);
    about_identity_text.set_hexpand(true);
    let about_identity_title = gtk::Label::new(Some("ROG Helper"));
    about_identity_title.set_xalign(0.0);
    about_identity_title.add_css_class("title-1");
    let about_identity_subtitle = gtk::Label::new(Some("Hardware Control Centre"));
    about_identity_subtitle.set_xalign(0.0);
    about_identity_subtitle.add_css_class("title-4");
    let about_identity_description = gtk::Label::new(Some(
        "A Linux-native interface for telemetry and capability-gated ASUS ROG laptop controls.",
    ));
    about_identity_description.set_xalign(0.0);
    about_identity_description.set_wrap(true);
    about_identity_description.add_css_class("dim-label");
    let about_version_badge = gtk::Label::new(Some(&format!("v{}", app_metadata.version)));
    about_version_badge.set_halign(gtk::Align::Start);
    about_version_badge.add_css_class("status-chip");
    about_version_badge.add_css_class("status-chip-info");
    about_identity_text.append(&about_identity_title);
    about_identity_text.append(&about_identity_subtitle);
    about_identity_text.append(&about_identity_description);
    about_identity_text.append(&about_version_badge);
    about_identity.append(&about_icon);
    about_identity.append(&about_identity_text);
    about_page.append(&about_identity);

    let about_app_group = adw::PreferencesGroup::builder()
        .title("Application Details")
        .build();
    let about_binary = pref_value_row(&about_app_group, "Binary", false);
    let about_license = pref_value_row(&about_app_group, "License", false);
    let about_build_identity = pref_value_row(&about_app_group, "UI build identity", false);
    about_build_identity.set_text(env!("ROG_HELPER_BUILD_ID"));
    let about_dbus = pref_value_row(&about_app_group, "Session DBus API", true);
    about_page.append(&about_app_group);

    let lifecycle_group = adw::PreferencesGroup::builder()
        .title(LIFECYCLE_GROUP_TITLE)
        .description("Window, tray, and login startup behavior.")
        .build();

    let close_behavior_combo = gtk::ComboBoxText::new();
    style_combo_control(&close_behavior_combo);
    close_behavior_combo.append(Some("minimize_to_tray"), "Minimize to tray");
    close_behavior_combo.append(Some("exit_application"), "Exit application");
    close_behavior_combo.set_active_id(Some(app_settings.ui.close_behavior.id()));
    let close_behavior_row = adw::ActionRow::builder()
        .title("On Close")
        .subtitle("Choose what the window close button does.")
        .build();
    close_behavior_row.add_suffix(&close_behavior_combo);
    close_behavior_row.set_activatable(false);
    lifecycle_group.add(&close_behavior_row);

    let launch_on_login_switch = gtk::Switch::new();
    launch_on_login_switch.set_active(app_settings.ui.launch_on_login);
    launch_on_login_switch.set_valign(gtk::Align::Center);
    let launch_on_login_row = adw::ActionRow::builder()
        .title("Launch on Login")
        .subtitle(autostart_status_message())
        .build();
    launch_on_login_row.add_suffix(&launch_on_login_switch);
    launch_on_login_row.set_activatable(false);
    lifecycle_group.add(&launch_on_login_row);

    let start_minimized_switch = gtk::Switch::new();
    start_minimized_switch.set_active(app_settings.ui.start_minimized_to_tray);
    start_minimized_switch.set_valign(gtk::Align::Center);
    let start_minimized_row = adw::ActionRow::builder()
        .title("Start Minimized to Tray")
        .subtitle("Open quietly in the background on startup.")
        .build();
    start_minimized_row.add_suffix(&start_minimized_switch);
    start_minimized_row.set_activatable(false);
    lifecycle_group.add(&start_minimized_row);

    let quit_app_button = gtk::Button::with_label("Quit");
    style_apply_button(&quit_app_button);
    quit_app_button.set_size_request(96, -1);
    let quit_app_row = adw::ActionRow::builder()
        .title("Exit Completely")
        .subtitle("Stop telemetry refresh, tray updates, and the background UI process.")
        .build();
    quit_app_row.add_suffix(&quit_app_button);
    quit_app_row.set_activatable(false);
    lifecycle_group.add(&quit_app_row);

    settings_page.append(&lifecycle_group);

    let display_group = adw::PreferencesGroup::builder()
        .title("Internal Display Refresh Rate")
        .description("X11 RandR only. Changes are manual, limited to advertised rates for the current panel mode, and are never applied by AC/Battery automation.")
        .build();
    let display_backend = pref_value_row(&display_group, "Session backend", false);
    let display_panel = pref_value_row(&display_group, "Internal panel", false);
    let display_rate_combo = gtk::ComboBoxText::new();
    style_combo_control(&display_rate_combo);
    let display_syncing = Rc::new(std::cell::Cell::new(false));
    let display_rate_row = adw::ActionRow::builder()
        .title("Refresh rate")
        .subtitle("Only rates advertised for the current resolution are offered.")
        .build();
    display_rate_row.add_suffix(&display_rate_combo);
    display_rate_row.set_activatable(false);
    display_group.add(&display_rate_row);
    let display_refresh_button = gtk::Button::with_label("Refresh");
    style_apply_button(&display_refresh_button);
    let display_apply_button = gtk::Button::with_label("Apply");
    style_apply_button(&display_apply_button);
    let display_action_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    display_action_box.append(&display_refresh_button);
    display_action_box.append(&display_apply_button);
    let display_action_row = adw::ActionRow::builder()
        .title("Display mode")
        .subtitle(
            "The app will verify the result and try to restore the previous rate if it fails.",
        )
        .build();
    display_action_row.add_suffix(&display_action_box);
    display_action_row.set_activatable(false);
    display_group.add(&display_action_row);
    let display_diagnostics = gtk::Label::new(Some("Checking display support…"));
    display_diagnostics.set_xalign(0.0);
    display_diagnostics.set_wrap(true);
    display_diagnostics.add_css_class("dim-label");
    display_group.add(&display_diagnostics);
    settings_page.append(&display_group);

    let dashboard_settings_group = adw::PreferencesGroup::builder()
        .title("Dashboard")
        .description("Choose which optional dashboard areas are visible.")
        .build();
    let settings_health_switch = settings_switch_row(
        &dashboard_settings_group,
        "Advanced System Health",
        "Show backend, access, and warning status on the dashboard.",
        app_settings.dashboard.show_system_health,
    );
    let settings_nvme_switch = settings_switch_row(
        &dashboard_settings_group,
        "Storage Card",
        "Show the physical drive summary and Storage shortcut.",
        app_settings.dashboard.show_nvme,
    );
    let settings_cooling_switch = settings_switch_row(
        &dashboard_settings_group,
        "Cooling Snapshot",
        "Show the dashboard thermal strip and fan RPM summary.",
        app_settings.dashboard.show_cooling_snapshot,
    );
    let settings_compact_switch = settings_switch_row(
        &dashboard_settings_group,
        "Compact Dashboard",
        "Reduce vertical spacing for smaller displays.",
        app_settings.dashboard.compact,
    );
    settings_page.append(&dashboard_settings_group);

    let thermal_notifications_group = adw::PreferencesGroup::builder()
        .title("Thermal Notifications")
        .description("Optional desktop notices use daemon-collected readings. They continue while this app is hidden or running in the background, and stop when it exits. Thresholds are your preferences, not hardware safety limits; this is not an emergency monitor and hardware sample age may be unknown.")
        .build();
    let thermal_notifications_enabled = settings_switch_row(
        &thermal_notifications_group,
        "Enable Desktop Notifications",
        "Notifications are off by default and never change hardware state.",
        app_settings.thermal_notifications.enabled,
    );
    let cpu_thermal_notification_enabled = gtk::Switch::new();
    cpu_thermal_notification_enabled.set_valign(gtk::Align::Center);
    cpu_thermal_notification_enabled.set_active(
        app_settings
            .thermal_notifications
            .cpu_temperature_threshold_c
            .is_some(),
    );
    let cpu_thermal_notification_threshold = gtk::SpinButton::with_range(1.0, 250.0, 1.0);
    style_spin_control(&cpu_thermal_notification_threshold, 3);
    cpu_thermal_notification_threshold.set_numeric(true);
    cpu_thermal_notification_threshold.set_value(f64::from(
        app_settings
            .thermal_notifications
            .cpu_temperature_threshold_c
            .unwrap_or(90),
    ));
    cpu_thermal_notification_threshold.set_sensitive(cpu_thermal_notification_enabled.is_active());
    let cpu_thermal_notification_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    cpu_thermal_notification_box.append(&cpu_thermal_notification_enabled);
    cpu_thermal_notification_box.append(&cpu_thermal_notification_threshold);
    let cpu_thermal_notification_row = adw::ActionRow::builder()
        .title("CPU temperature threshold")
        .subtitle("Two fresh daemon observations above this value trigger one notice.")
        .build();
    cpu_thermal_notification_row.add_suffix(&cpu_thermal_notification_box);
    cpu_thermal_notification_row.set_activatable(false);
    thermal_notifications_group.add(&cpu_thermal_notification_row);

    let gpu_thermal_notification_enabled = gtk::Switch::new();
    gpu_thermal_notification_enabled.set_valign(gtk::Align::Center);
    gpu_thermal_notification_enabled.set_active(
        app_settings
            .thermal_notifications
            .gpu_temperature_threshold_c
            .is_some(),
    );
    let gpu_thermal_notification_threshold = gtk::SpinButton::with_range(1.0, 250.0, 1.0);
    style_spin_control(&gpu_thermal_notification_threshold, 3);
    gpu_thermal_notification_threshold.set_numeric(true);
    gpu_thermal_notification_threshold.set_value(f64::from(
        app_settings
            .thermal_notifications
            .gpu_temperature_threshold_c
            .unwrap_or(90),
    ));
    gpu_thermal_notification_threshold.set_sensitive(gpu_thermal_notification_enabled.is_active());
    let gpu_thermal_notification_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    gpu_thermal_notification_box.append(&gpu_thermal_notification_enabled);
    gpu_thermal_notification_box.append(&gpu_thermal_notification_threshold);
    let gpu_thermal_notification_row = adw::ActionRow::builder()
        .title("GPU temperature threshold")
        .subtitle("Two fresh daemon observations above this value trigger one notice.")
        .build();
    gpu_thermal_notification_row.add_suffix(&gpu_thermal_notification_box);
    gpu_thermal_notification_row.set_activatable(false);
    thermal_notifications_group.add(&gpu_thermal_notification_row);

    let thermal_sensor_notifications = settings_switch_row(
        &thermal_notifications_group,
        "Sensor availability changes",
        "Notify when a reported thermal sensor becomes unavailable or recovers.",
        app_settings.thermal_notifications.sensor_availability,
    );
    let thermal_trend_notifications = settings_switch_row(
        &thermal_notifications_group,
        "Observed temperature trends",
        "Notify about evidence-based rising trends; this is not an overheating diagnosis.",
        app_settings.thermal_notifications.temperature_trends,
    );
    let thermal_recovery_notifications = settings_switch_row(
        &thermal_notifications_group,
        "Recovery notices",
        "Notify when a temperature alert or sensor availability state recovers.",
        app_settings.thermal_notifications.recovery_notifications,
    );
    settings_page.append(&thermal_notifications_group);
    let thermal_notifications_syncing = Rc::new(std::cell::Cell::new(false));

    let control_settings_group = adw::PreferencesGroup::builder()
        .title("Control Preferences")
        .description("Remembered values are suggestions only and are never applied at startup.")
        .build();
    let remember_charge_switch = gtk::Switch::new();
    remember_charge_switch.set_valign(gtk::Align::Center);
    remember_charge_switch.set_active(app_settings.controls.preferred_charge_limit.is_some());
    let preferred_charge_spin = gtk::SpinButton::with_range(40.0, 100.0, 5.0);
    style_spin_control(&preferred_charge_spin, 5);
    preferred_charge_spin.set_numeric(true);
    preferred_charge_spin
        .set_value(app_settings.controls.preferred_charge_limit.unwrap_or(80) as f64);
    preferred_charge_spin.set_sensitive(remember_charge_switch.is_active());
    let preferred_charge_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    preferred_charge_box.append(&remember_charge_switch);
    preferred_charge_box.append(&preferred_charge_spin);
    let preferred_charge_row = adw::ActionRow::builder()
        .title("Preferred Charge Limit")
        .subtitle("Remember a value for manual use; enabling this does not change the battery.")
        .build();
    preferred_charge_row.add_suffix(&preferred_charge_box);
    preferred_charge_row.set_activatable(false);
    control_settings_group.add(&preferred_charge_row);

    let preferred_profile_combo = gtk::ComboBoxText::new();
    style_combo_control(&preferred_profile_combo);
    preferred_profile_combo.append(Some("none"), "Do not remember");
    preferred_profile_combo.append(Some("Silent"), "Quiet");
    preferred_profile_combo.append(Some("Balanced"), "Balanced");
    preferred_profile_combo.append(Some("Turbo"), "Turbo");
    preferred_profile_combo.set_active_id(Some(
        app_settings
            .controls
            .last_manual_profile
            .as_deref()
            .unwrap_or("none"),
    ));
    let preferred_profile_row = adw::ActionRow::builder()
        .title("Last Manual Profile")
        .subtitle("Remember the last manually selected profile without applying it on launch.")
        .build();
    preferred_profile_row.add_suffix(&preferred_profile_combo);
    preferred_profile_row.set_activatable(false);
    control_settings_group.add(&preferred_profile_row);
    settings_page.append(&control_settings_group);

    let saved_profiles_group = adw::PreferencesGroup::builder()
        .title("Saved Profiles")
        .description("Edit named desired settings. Saving a profile never applies it to hardware.")
        .build();
    let saved_profile_select = gtk::ComboBoxText::new();
    style_combo_control(&saved_profile_select);
    let saved_profile_select_row = adw::ActionRow::builder()
        .title("Profile")
        .subtitle("Select a saved preset to edit or duplicate.")
        .build();
    saved_profile_select_row.add_suffix(&saved_profile_select);
    saved_profile_select_row.set_activatable(false);
    saved_profiles_group.add(&saved_profile_select_row);

    let saved_profile_name = gtk::Entry::new();
    saved_profile_name.set_placeholder_text(Some("e.g. Quiet study"));
    saved_profile_name.set_width_chars(22);
    let saved_profile_name_row = adw::ActionRow::builder()
        .title("Name")
        .subtitle("Names are unique; renaming keeps the profile ID stable.")
        .build();
    saved_profile_name_row.add_suffix(&saved_profile_name);
    saved_profile_name_row.set_activatable(false);
    saved_profiles_group.add(&saved_profile_name_row);

    let saved_profile_platform = gtk::ComboBoxText::new();
    style_combo_control(&saved_profile_platform);
    saved_profile_platform.append(Some("unchanged"), "Unchanged");
    saved_profile_platform.append(Some("silent"), "Quiet");
    saved_profile_platform.append(Some("balanced"), "Balanced");
    saved_profile_platform.append(Some("turbo"), "Turbo");
    let saved_profile_platform_row = adw::ActionRow::builder()
        .title("ASUS Platform Profile")
        .subtitle("Desired value only; hardware capability is checked when later applied.")
        .build();
    saved_profile_platform_row.add_suffix(&saved_profile_platform);
    saved_profile_platform_row.set_activatable(false);
    saved_profiles_group.add(&saved_profile_platform_row);

    let saved_profile_charge_enabled = gtk::Switch::new();
    saved_profile_charge_enabled.set_valign(gtk::Align::Center);
    let saved_profile_charge_limit = gtk::SpinButton::with_range(40.0, 100.0, 5.0);
    style_spin_control(&saved_profile_charge_limit, 5);
    saved_profile_charge_limit.set_numeric(true);
    let saved_profile_charge_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    saved_profile_charge_box.append(&saved_profile_charge_enabled);
    saved_profile_charge_box.append(&saved_profile_charge_limit);
    let saved_profile_charge_row = adw::ActionRow::builder()
        .title("Battery Charge Limit")
        .subtitle("Optional desired value; saving does not change the battery limit.")
        .build();
    saved_profile_charge_row.add_suffix(&saved_profile_charge_box);
    saved_profile_charge_row.set_activatable(false);
    saved_profiles_group.add(&saved_profile_charge_row);

    let saved_profile_summary = gtk::Label::new(Some("No profile selected."));
    saved_profile_summary.set_xalign(0.0);
    saved_profile_summary.set_wrap(true);
    saved_profile_summary.add_css_class("dim-label");
    saved_profiles_group.add(&saved_profile_summary);

    let saved_profile_actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    saved_profile_actions.set_halign(gtk::Align::End);
    let saved_profile_create = gtk::Button::with_label("Create");
    let saved_profile_duplicate = gtk::Button::with_label("Duplicate");
    let saved_profile_save = gtk::Button::with_label("Save Changes");
    let saved_profile_delete = gtk::Button::with_label("Delete…");
    saved_profile_delete.add_css_class("destructive-action");
    for button in [
        &saved_profile_create,
        &saved_profile_duplicate,
        &saved_profile_save,
        &saved_profile_delete,
    ] {
        button.add_css_class("suggested-action");
        saved_profile_actions.append(button);
    }
    saved_profile_delete.remove_css_class("suggested-action");
    saved_profiles_group.add(&saved_profile_actions);
    settings_page.append(&saved_profiles_group);
    let saved_profile_syncing = Rc::new(std::cell::Cell::new(false));

    let backup_group = adw::PreferencesGroup::builder()
        .title("Settings Backup")
        .description(SETTINGS_BACKUP_DESCRIPTION)
        .build();
    let export_settings_button = gtk::Button::with_label("Export Settings…");
    export_settings_button.add_css_class("suggested-action");
    let export_settings_row = adw::ActionRow::builder()
        .title("Create a private TOML backup")
        .subtitle("A new file is created; an existing destination is never replaced.")
        .build();
    export_settings_row.add_suffix(&export_settings_button);
    export_settings_row.set_activatable(false);
    backup_group.add(&export_settings_row);
    let export_settings_status = gtk::Label::new(None);
    export_settings_status.set_xalign(0.0);
    export_settings_status.set_wrap(true);
    export_settings_status.add_css_class("dim-label");
    backup_group.add(&export_settings_status);
    settings_page.append(&backup_group);

    let automation_group = adw::PreferencesGroup::builder()
        .title("AC / Battery Automation")
        .description("After a stable power-source change, select a saved preset. Automation is opt-in; privileged, fan, lighting, and GPU actions are skipped.")
        .build();
    let automation_enabled = gtk::Switch::new();
    automation_enabled.set_valign(gtk::Align::Center);
    automation_enabled.set_active(app_settings.automation.enabled);
    let automation_enabled_row = adw::ActionRow::builder()
        .title("Enable Automation")
        .subtitle("Manual hardware controls pause automation until you resume it.")
        .build();
    automation_enabled_row.add_suffix(&automation_enabled);
    automation_enabled_row.set_activatable(false);
    automation_group.add(&automation_enabled_row);
    let automation_ac_profile = gtk::ComboBoxText::new();
    style_combo_control(&automation_ac_profile);
    let automation_ac_row = adw::ActionRow::builder().title("AC Preset").build();
    automation_ac_row.add_suffix(&automation_ac_profile);
    automation_ac_row.set_activatable(false);
    automation_group.add(&automation_ac_row);
    let automation_battery_profile = gtk::ComboBoxText::new();
    style_combo_control(&automation_battery_profile);
    let automation_battery_row = adw::ActionRow::builder().title("Battery Preset").build();
    automation_battery_row.add_suffix(&automation_battery_profile);
    automation_battery_row.set_activatable(false);
    automation_group.add(&automation_battery_row);
    let automation_recovery_profile = gtk::ComboBoxText::new();
    style_combo_control(&automation_recovery_profile);
    let automation_recovery_row = adw::ActionRow::builder()
        .title("Battery Recovery Preset")
        .subtitle(
            "Optional preset applied at the upper threshold; it never falls back to the AC preset.",
        )
        .build();
    automation_recovery_row.add_suffix(&automation_recovery_profile);
    automation_recovery_row.set_activatable(false);
    automation_group.add(&automation_recovery_row);
    let automation_threshold = gtk::SpinButton::with_range(0.0, 100.0, 5.0);
    style_spin_control(&automation_threshold, 0);
    automation_threshold.set_numeric(true);
    automation_threshold.set_value(
        app_settings
            .automation
            .battery_threshold_percent
            .unwrap_or(0) as f64,
    );
    let automation_threshold_row = adw::ActionRow::builder()
        .title("Battery Lower Threshold")
        .subtitle(
            "0 disables the Battery trigger; otherwise it activates at or below this percentage.",
        )
        .build();
    automation_threshold_row.add_suffix(&automation_threshold);
    automation_threshold_row.set_activatable(false);
    automation_group.add(&automation_threshold_row);
    let automation_return_threshold = gtk::SpinButton::with_range(0.0, 100.0, 5.0);
    style_spin_control(&automation_return_threshold, 0);
    automation_return_threshold.set_numeric(true);
    automation_return_threshold.set_value(
        app_settings
            .automation
            .battery_return_threshold_percent
            .unwrap_or(0) as f64,
    );
    let automation_return_threshold_row = adw::ActionRow::builder()
        .title("Battery Return Threshold")
        .subtitle("0 disables recovery; otherwise the explicitly selected recovery preset applies at or above this percentage. Must be higher than the lower threshold.")
        .build();
    automation_return_threshold_row.add_suffix(&automation_return_threshold);
    automation_return_threshold_row.set_activatable(false);
    automation_group.add(&automation_return_threshold_row);
    let automation_state_label = gtk::Label::new(Some("Disabled"));
    automation_state_label.set_xalign(0.0);
    automation_state_label.set_wrap(true);
    automation_state_label.add_css_class("title-4");
    automation_group.add(&automation_state_label);
    let automation_explanation_label = gtk::Label::new(Some("Automation is disabled."));
    automation_explanation_label.set_xalign(0.0);
    automation_explanation_label.set_wrap(true);
    automation_explanation_label.add_css_class("dim-label");
    automation_group.add(&automation_explanation_label);
    let automation_result_label =
        gtk::Label::new(Some("No automatic profile has been applied this session."));
    automation_result_label.set_xalign(0.0);
    automation_result_label.set_wrap(true);
    automation_group.add(&automation_result_label);
    let automation_resume = gtk::Button::with_label("Resume Automation");
    automation_resume.add_css_class("suggested-action");
    automation_resume.set_halign(gtk::Align::End);
    automation_group.add(&automation_resume);
    settings_page.append(&automation_group);
    let automation_syncing = Rc::new(std::cell::Cell::new(false));

    let desktop_name =
        std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown desktop".to_string());
    let shortcut_backend = if desktop_name.to_ascii_lowercase().contains("cinnamon") {
        "Cinnamon custom shortcuts (manual binding)".to_string()
    } else if desktop_name == "unknown desktop" {
        "desktop shortcut settings unavailable (desktop not detected)".to_string()
    } else {
        format!("{desktop_name} custom shortcuts (manual binding)")
    };
    let shortcuts_group = adw::PreferencesGroup::builder()
        .title("Desktop Shortcuts")
        .description(format!("Detected shortcut backend: {shortcut_backend}. Your desktop manages these bindings. Bind these semantic CLI commands in your desktop's shortcut settings.").as_str())
        .build();
    for (title, command) in [
        ("Cycle performance profile", "rog-helper profile cycle"),
        (
            "Keyboard brightness up",
            "rog-helper lighting brightness up",
        ),
        (
            "Keyboard brightness down",
            "rog-helper lighting brightness down",
        ),
        (
            "Toggle keyboard brightness",
            "rog-helper lighting brightness toggle",
        ),
        ("Pause automation", "rog-helper automation pause"),
        ("Resume automation", "rog-helper automation resume"),
    ] {
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle(command)
            .build();
        row.set_activatable(false);
        shortcuts_group.add(&row);
    }
    let shortcut_note = gtk::Label::new(Some(
        "On Cinnamon: System Settings → Keyboard → Shortcuts → Custom Shortcuts. The desktop owns the mappings; current bindings are not discoverable here. Profile and brightness actions use rog-helperd and report unavailable capabilities instead of guessing.",
    ));
    shortcut_note.set_wrap(true);
    shortcut_note.set_xalign(0.0);
    shortcut_note.add_css_class("dim-label");
    shortcuts_group.add(&shortcut_note);
    settings_page.append(&shortcuts_group);

    let reset_group = adw::PreferencesGroup::builder()
        .title("Reset")
        .description(
            "Reset only rog-helper configuration. Hardware state and other files are untouched.",
        )
        .build();
    let reset_settings_button = gtk::Button::with_label("Reset to Defaults");
    reset_settings_button.add_css_class("destructive-action");
    let reset_settings_row = adw::ActionRow::builder()
        .title("Reset All Settings")
        .subtitle("Restore the versioned configuration defaults after confirmation.")
        .build();
    reset_settings_row.add_suffix(&reset_settings_button);
    reset_settings_row.set_activatable(false);
    reset_group.add(&reset_settings_row);
    settings_page.append(&reset_group);
    let settings = clamped_scroller(&settings_page);

    let about_project_group = adw::PreferencesGroup::builder().title("Project").build();
    let about_authors = pref_value_row(&about_project_group, "Authors", false);
    let about_repository = pref_value_row(&about_project_group, "Repository", false);
    let about_maintainer = pref_value_row(&about_project_group, "Maintainer", false);
    let about_maintainer_github = pref_value_row(&about_project_group, "Maintainer GitHub", false);
    about_page.append(&about_project_group);

    let about_support_group = adw::PreferencesGroup::builder()
        .title("Update &amp; Support")
        .description(format!(
            "Installed version: {}. Manual checks use the GitHub Releases API and fall back to opening the latest release page when automatic replacement is not safe for the current installation.",
            app_metadata.version
        ))
        .build();
    let about_latest_release = pref_value_row(&about_support_group, "Latest Release", false);
    let about_update_status = pref_value_row(&about_support_group, "Status", false);
    let about_last_check = pref_value_row(&about_support_group, "Last Checked", false);
    let about_last_result = pref_value_row(&about_support_group, "Last Result", false);
    let about_release_notes = pref_value_row(&about_support_group, "Release Notes", false);

    let release_notes_full = gtk::Label::new(None);
    release_notes_full.set_xalign(0.0);
    release_notes_full.set_wrap(true);
    release_notes_full.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    release_notes_full.set_selectable(true);
    release_notes_full.add_css_class("dim-label");
    let release_notes_expander = gtk::Expander::new(Some("Show full release notes"));
    release_notes_expander.set_child(Some(&release_notes_full));
    release_notes_expander.set_visible(false);
    about_support_group.add(&release_notes_expander);

    let check_updates_button = gtk::Button::with_label("Check for Updates");
    style_apply_button(&check_updates_button);
    check_updates_button.set_size_request(156, -1);
    let check_updates_row = adw::ActionRow::builder()
        .title("Manual Check")
        .subtitle("Query the latest GitHub release without blocking the UI.")
        .build();
    check_updates_row.add_suffix(&check_updates_button);
    check_updates_row.set_activatable(false);
    about_support_group.add(&check_updates_row);

    let update_action_button = gtk::Button::with_label("Open Releases");
    style_apply_button(&update_action_button);
    update_action_button.set_size_request(132, -1);
    let update_action_row = adw::ActionRow::builder()
        .title("Update")
        .subtitle("Open the latest release page in your browser.")
        .build();
    update_action_row.add_suffix(&update_action_button);
    update_action_row.set_activatable(false);
    about_support_group.add(&update_action_row);

    let open_source_button = gtk::Button::with_label("Open GitHub");
    style_apply_button(&open_source_button);
    open_source_button.set_size_request(124, -1);
    let open_source_row = adw::ActionRow::builder()
        .title("Source")
        .subtitle("Open the project repository in your browser.")
        .build();
    open_source_row.add_suffix(&open_source_button);
    open_source_row.set_activatable(false);
    about_support_group.add(&open_source_row);

    let support_button = gtk::Button::with_label("Open Repository");
    style_apply_button(&support_button);
    support_button.set_size_request(140, -1);
    let support_row = adw::ActionRow::builder()
        .title("Support")
        .subtitle("Repository home, README, and release downloads.")
        .build();
    support_row.add_suffix(&support_button);
    support_row.set_activatable(false);
    about_support_group.add(&support_row);

    let report_issue_button = gtk::Button::with_label("Report Issue");
    style_apply_button(&report_issue_button);
    report_issue_button.set_size_request(126, -1);
    let report_issue_row = adw::ActionRow::builder()
        .title("Issue Reporting")
        .subtitle("Open the GitHub issues page for this project.")
        .build();
    report_issue_row.add_suffix(&report_issue_button);
    report_issue_row.set_activatable(false);
    about_support_group.add(&report_issue_row);

    about_page.append(&about_support_group);

    about_binary.set_text(&app_metadata.binary_name);
    about_license.set_text(&app_metadata.license);
    about_dbus.set_text(&format!(
        "{DAEMON_DBUS_NAME} {DAEMON_DBUS_PATH} ({DAEMON_DBUS_IFACE})"
    ));
    about_authors.set_text(&app_metadata.authors);
    about_repository.set_text(
        app_metadata
            .repository_url
            .as_deref()
            .unwrap_or("Repository URL is not configured."),
    );
    about_maintainer.set_text(&app_metadata.maintainer_name);
    about_maintainer_github.set_text(
        app_metadata
            .maintainer_url
            .as_deref()
            .unwrap_or("Maintainer GitHub URL is not configured."),
    );

    let initial_update_state = shared
        .lock()
        .ok()
        .map(|st| st.update_state.clone())
        .unwrap_or_default();
    about_latest_release.set_text(
        initial_update_state
            .latest_version
            .as_deref()
            .unwrap_or("Waiting for a manual check."),
    );
    about_update_status.set_text(&initial_update_state.status_text);
    about_last_check.set_text(
        &initial_update_state
            .last_checked_unix
            .map(format_timestamp_local)
            .unwrap_or_else(|| "Not checked in this session.".to_string()),
    );
    about_last_result.set_text(&initial_update_state.last_result_text);
    about_release_notes.set_text(
        initial_update_state
            .release_notes_preview
            .as_deref()
            .unwrap_or("Release notes from the latest checked release will appear here."),
    );

    if let Some(notes) = initial_update_state.release_notes_full.as_deref() {
        release_notes_full.set_text(notes);
        release_notes_expander.set_visible(true);
    } else {
        release_notes_full.set_text("");
        release_notes_expander.set_visible(false);
    }

    open_source_button.set_sensitive(app_metadata.repository_url.is_some());
    support_button.set_sensitive(app_metadata.repository_url.is_some());
    report_issue_button.set_sensitive(app_metadata.issues_url.is_some());

    {
        let shared = shared.clone();
        display_refresh_button.connect_clicked(move |_| {
            if let Ok(mut state) = shared.lock() {
                if !state.display_action_in_progress {
                    state.pending_display_refresh = true;
                    state.mark_render_dirty();
                }
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = display_syncing.clone();
        display_rate_combo.connect_changed(move |combo| {
            if syncing.get() {
                return;
            }
            let rate = combo.active_id().and_then(|id| id.parse::<f64>().ok());
            if let Ok(mut state) = shared.lock() {
                state.display_draft_rate = rate;
                state.mark_render_dirty();
            }
        });
    }
    {
        let shared = shared.clone();
        display_apply_button.connect_clicked(move |_| {
            if let Ok(mut state) = shared.lock() {
                if !state.display_action_in_progress
                    && state.display_snapshot.supported()
                    && state.display_draft_rate.is_some()
                {
                    state.pending_display_apply = state.display_draft_rate;
                    state.mark_render_dirty();
                }
            }
        });
    }
    {
        let shared = shared.clone();
        close_behavior_combo.connect_changed(move |combo| {
            let behavior = combo
                .active_id()
                .and_then(|id| CloseBehavior::from_id(&id))
                .unwrap_or(CloseBehavior::MinimizeToTray);
            if let Err(error) = persist_settings_change(&shared, |settings| {
                settings.ui.close_behavior = behavior;
            }) {
                if let Ok(mut st) = shared.lock() {
                    st.pending_toast = Some((error, true));
                }
            }
        });
    }
    {
        let shared = shared.clone();
        launch_on_login_switch.connect_state_set(move |_, enabled| {
            match persist_settings_change(&shared, |settings| {
                settings.ui.launch_on_login = enabled;
            }) {
                Ok(_) => glib::Propagation::Proceed,
                Err(error) => {
                    if let Ok(mut st) = shared.lock() {
                        st.pending_toast = Some((error, true));
                    }
                    glib::Propagation::Stop
                }
            }
        });
    }
    {
        let shared = shared.clone();
        start_minimized_switch.connect_state_set(move |_, enabled| {
            match persist_settings_change(&shared, |settings| {
                settings.ui.start_minimized_to_tray = enabled;
            }) {
                Ok(_) => glib::Propagation::Proceed,
                Err(error) => {
                    if let Ok(mut st) = shared.lock() {
                        st.pending_toast = Some((error, true));
                    }
                    glib::Propagation::Stop
                }
            }
        });
    }
    for (switch, update) in [
        (settings_health_switch.clone(), 0_u8),
        (settings_nvme_switch.clone(), 1_u8),
        (settings_cooling_switch.clone(), 2_u8),
        (settings_compact_switch.clone(), 3_u8),
    ] {
        let shared = shared.clone();
        switch.connect_state_set(move |_, enabled| {
            let result = persist_settings_change(&shared, |settings| match update {
                0 => settings.dashboard.show_system_health = enabled,
                1 => settings.dashboard.show_nvme = enabled,
                2 => settings.dashboard.show_cooling_snapshot = enabled,
                _ => settings.dashboard.compact = enabled,
            });
            if let Err(error) = result {
                if let Ok(mut st) = shared.lock() {
                    st.pending_toast = Some((error, true));
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    {
        let shared = shared.clone();
        thermal_notifications_enabled.connect_state_set(move |_, enabled| {
            match persist_settings_change(&shared, |settings| {
                settings.thermal_notifications.enabled = enabled;
            }) {
                Ok(_) => glib::Propagation::Proceed,
                Err(error) => {
                    if let Ok(mut state) = shared.lock() {
                        state.pending_toast = Some((error, true));
                    }
                    glib::Propagation::Stop
                }
            }
        });
    }
    for (switch, spin, is_cpu) in [
        (
            cpu_thermal_notification_enabled.clone(),
            cpu_thermal_notification_threshold.clone(),
            true,
        ),
        (
            gpu_thermal_notification_enabled.clone(),
            gpu_thermal_notification_threshold.clone(),
            false,
        ),
    ] {
        let shared_for_switch = shared.clone();
        let shared_for_error = shared.clone();
        let spin_for_switch = spin.clone();
        let syncing = thermal_notifications_syncing.clone();
        switch.connect_state_set(move |switch, enabled| {
            if syncing.get() {
                return glib::Propagation::Proceed;
            }
            spin_for_switch.set_sensitive(enabled);
            let threshold =
                enabled.then_some(spin_for_switch.value().round().clamp(1.0, 250.0) as u16);
            match persist_settings_change(&shared_for_switch, |settings| {
                if is_cpu {
                    settings.thermal_notifications.cpu_temperature_threshold_c = threshold;
                } else {
                    settings.thermal_notifications.gpu_temperature_threshold_c = threshold;
                }
            }) {
                Ok(_) => glib::Propagation::Proceed,
                Err(error) => {
                    if let Ok(mut state) = shared_for_error.lock() {
                        state.pending_toast = Some((error, true));
                    }
                    switch.set_active(!enabled);
                    glib::Propagation::Stop
                }
            }
        });
        let shared_for_value = shared.clone();
        let syncing = thermal_notifications_syncing.clone();
        spin.connect_value_changed(move |spin| {
            if syncing.get() || !switch.is_active() {
                return;
            }
            let threshold = spin.value().round().clamp(1.0, 250.0) as u16;
            if let Err(error) = persist_settings_change(&shared_for_value, |settings| {
                if is_cpu {
                    settings.thermal_notifications.cpu_temperature_threshold_c = Some(threshold);
                } else {
                    settings.thermal_notifications.gpu_temperature_threshold_c = Some(threshold);
                }
            }) {
                if let Ok(mut state) = shared_for_value.lock() {
                    state.pending_toast = Some((error, true));
                }
            }
        });
    }
    for (switch, availability) in [
        (thermal_sensor_notifications.clone(), true),
        (thermal_trend_notifications.clone(), false),
    ] {
        let shared = shared.clone();
        let syncing = thermal_notifications_syncing.clone();
        switch.connect_state_set(move |_, enabled| {
            if syncing.get() {
                return glib::Propagation::Proceed;
            }
            match persist_settings_change(&shared, |settings| {
                if availability {
                    settings.thermal_notifications.sensor_availability = enabled;
                } else {
                    settings.thermal_notifications.temperature_trends = enabled;
                }
            }) {
                Ok(_) => glib::Propagation::Proceed,
                Err(error) => {
                    if let Ok(mut state) = shared.lock() {
                        state.pending_toast = Some((error, true));
                    }
                    glib::Propagation::Stop
                }
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = thermal_notifications_syncing.clone();
        thermal_recovery_notifications.connect_state_set(move |_, enabled| {
            if syncing.get() {
                return glib::Propagation::Proceed;
            }
            match persist_settings_change(&shared, |settings| {
                settings.thermal_notifications.recovery_notifications = enabled;
            }) {
                Ok(_) => glib::Propagation::Proceed,
                Err(error) => {
                    if let Ok(mut state) = shared.lock() {
                        state.pending_toast = Some((error, true));
                    }
                    glib::Propagation::Stop
                }
            }
        });
    }
    {
        let shared = shared.clone();
        let preferred_charge_spin = preferred_charge_spin.clone();
        remember_charge_switch.connect_state_set(move |_, enabled| {
            preferred_charge_spin.set_sensitive(enabled);
            let value = preferred_charge_spin.value().round().clamp(40.0, 100.0) as u8;
            match persist_settings_change(&shared, |settings| {
                settings.controls.preferred_charge_limit = enabled.then_some(value);
            }) {
                Ok(_) => glib::Propagation::Proceed,
                Err(error) => {
                    if let Ok(mut st) = shared.lock() {
                        st.pending_toast = Some((error, true));
                    }
                    glib::Propagation::Stop
                }
            }
        });
    }
    {
        let shared = shared.clone();
        preferred_charge_spin.connect_value_changed(move |spin| {
            let enabled = shared
                .lock()
                .map(|st| st.settings.controls.preferred_charge_limit.is_some())
                .unwrap_or(false);
            if enabled {
                let value = spin.value().round().clamp(40.0, 100.0) as u8;
                let _ = persist_settings_change(&shared, |settings| {
                    settings.controls.preferred_charge_limit = Some(value);
                });
            }
        });
    }
    {
        let shared = shared.clone();
        preferred_profile_combo.connect_changed(move |combo| {
            let profile = combo
                .active_id()
                .filter(|value| value.as_str() != "none")
                .map(|value| value.to_string());
            if let Err(error) = persist_settings_change(&shared, |settings| {
                settings.controls.last_manual_profile = profile;
            }) {
                if let Ok(mut st) = shared.lock() {
                    st.pending_toast = Some((error, true));
                }
            }
        });
    }
    {
        let shared = shared.clone();
        automation_enabled.connect_state_set(move |_, enabled| {
            if enabled {
                let has_rules = shared.lock().is_ok_and(|state| {
                    state.settings.automation.ac_profile_id.is_some()
                        && state.settings.automation.battery_profile_id.is_some()
                });
                if !has_rules {
                    if let Ok(mut state) = shared.lock() {
                        state.pending_toast = Some((
                            "Choose both AC and Battery presets before enabling automation.".into(),
                            true,
                        ));
                        state.mark_render_dirty();
                    }
                    return glib::Propagation::Stop;
                }
            }
            match persist_settings_change(&shared, |settings| settings.automation.enabled = enabled)
            {
                Ok(_) => glib::Propagation::Proceed,
                Err(error) => {
                    if let Ok(mut state) = shared.lock() {
                        state.pending_toast = Some((error, true));
                    }
                    glib::Propagation::Stop
                }
            }
        });
    }
    for (selector, profile_kind) in [
        (automation_ac_profile.clone(), 0),
        (automation_battery_profile.clone(), 1),
        (automation_recovery_profile.clone(), 2),
    ] {
        let shared = shared.clone();
        let syncing = automation_syncing.clone();
        selector.connect_changed(move |combo| {
            if syncing.get() {
                return;
            }
            let selected = combo
                .active_id()
                .filter(|id| id.as_str() != "none")
                .map(|id| id.to_string());
            if let Err(error) = persist_settings_change(&shared, |settings| match profile_kind {
                0 => settings.automation.ac_profile_id = selected,
                1 => settings.automation.battery_profile_id = selected,
                _ => settings.automation.battery_recovery_profile_id = selected,
            }) {
                if let Ok(mut state) = shared.lock() {
                    state.pending_toast = Some((error, true));
                }
            }
        });
    }
    {
        let shared = shared.clone();
        automation_threshold.connect_value_changed(move |spin| {
            let value = spin.value().round() as u8;
            let threshold = (value > 0).then_some(value);
            if let Err(error) = persist_settings_change(&shared, |settings| {
                settings.automation.battery_threshold_percent = threshold;
            }) {
                if let Ok(mut state) = shared.lock() {
                    state.pending_toast = Some((error, true));
                    state.mark_render_dirty();
                }
            }
        });
    }
    {
        let shared = shared.clone();
        automation_return_threshold.connect_value_changed(move |spin| {
            let value = spin.value().round() as u8;
            let threshold = (value > 0).then_some(value);
            if let Err(error) = persist_settings_change(&shared, |settings| {
                settings.automation.battery_return_threshold_percent = threshold;
            }) {
                if let Ok(mut state) = shared.lock() {
                    state.pending_toast = Some((error, true));
                    state.mark_render_dirty();
                }
            }
        });
    }
    {
        let shared = shared.clone();
        automation_resume.connect_clicked(move |_| {
            if let Ok(mut state) = shared.lock() {
                state.pending_resume_automation = true;
                state.mark_render_dirty();
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = saved_profile_syncing.clone();
        let selector = saved_profile_select.clone();
        saved_profile_select.connect_changed(move |combo| {
            if syncing.get() {
                return;
            }
            let selected = combo.active_id().map(|id| id.to_string());
            if let Ok(mut st) = shared.lock() {
                let dirty = st.saved_profile_draft.as_ref().is_some_and(|draft| {
                    st.settings
                        .profiles
                        .iter()
                        .find(|profile| profile.id == draft.id)
                        .is_some_and(|saved| saved != draft)
                });
                if dirty {
                    let active = st
                        .selected_saved_profile_id
                        .as_ref()
                        .and_then(|id| st.settings.profiles.iter().position(|profile| &profile.id == id))
                        .map(|index| index as u32 + 1)
                        .or(Some(0));
                    syncing.set(true);
                    if selector.active() != active {
                        selector.set_active(active);
                    }
                    syncing.set(false);
                    st.pending_toast = Some((
                        "Save profile changes before selecting another profile, or restore the edited fields.".into(),
                        true,
                    ));
                    st.mark_render_dirty();
                    return;
                }
                st.selected_saved_profile_id = selected.clone();
                st.saved_profile_draft = selected.and_then(|id| {
                    st.settings
                        .profiles
                        .iter()
                        .find(|profile| profile.id == id)
                        .cloned()
                });
                st.saved_profile_charge_limit_value = st
                    .saved_profile_draft
                    .as_ref()
                    .and_then(|profile| profile.settings.battery_charge_limit)
                    .unwrap_or(80);
                st.mark_render_dirty();
            }
        });
    }
    {
        let shared = shared.clone();
        let syncing = saved_profile_syncing.clone();
        let name = saved_profile_name.clone();
        let platform = saved_profile_platform.clone();
        let charge_enabled = saved_profile_charge_enabled.clone();
        let charge_limit = saved_profile_charge_limit.clone();
        saved_profile_name.connect_changed(move |_| {
            sync_saved_profile_form(
                &shared,
                &syncing,
                &name,
                &platform,
                &charge_enabled,
                &charge_limit,
                None,
            );
        });
    }
    {
        let shared = shared.clone();
        let syncing = saved_profile_syncing.clone();
        let name = saved_profile_name.clone();
        let platform = saved_profile_platform.clone();
        let charge_enabled = saved_profile_charge_enabled.clone();
        let charge_limit = saved_profile_charge_limit.clone();
        saved_profile_platform.connect_changed(move |_| {
            sync_saved_profile_form(
                &shared,
                &syncing,
                &name,
                &platform,
                &charge_enabled,
                &charge_limit,
                None,
            );
        });
    }
    {
        let shared = shared.clone();
        let syncing = saved_profile_syncing.clone();
        let name = saved_profile_name.clone();
        let platform = saved_profile_platform.clone();
        let charge_enabled = saved_profile_charge_enabled.clone();
        let charge_limit = saved_profile_charge_limit.clone();
        saved_profile_charge_enabled.connect_state_set(move |_, active| {
            sync_saved_profile_form(
                &shared,
                &syncing,
                &name,
                &platform,
                &charge_enabled,
                &charge_limit,
                Some(active),
            );
            glib::Propagation::Proceed
        });
    }
    {
        let shared = shared.clone();
        let syncing = saved_profile_syncing.clone();
        let name = saved_profile_name.clone();
        let platform = saved_profile_platform.clone();
        let charge_enabled = saved_profile_charge_enabled.clone();
        let charge_limit = saved_profile_charge_limit.clone();
        saved_profile_charge_limit.connect_value_changed(move |_| {
            sync_saved_profile_form(
                &shared,
                &syncing,
                &name,
                &platform,
                &charge_enabled,
                &charge_limit,
                None,
            );
        });
    }
    {
        let shared = shared.clone();
        let name = saved_profile_name.clone();
        let platform = saved_profile_platform.clone();
        let charge_enabled = saved_profile_charge_enabled.clone();
        let charge_limit = saved_profile_charge_limit.clone();
        saved_profile_create.connect_clicked(move |_| {
            let settings = saved_profile_form_settings(
                &shared,
                &platform,
                &charge_enabled,
                &charge_limit,
                false,
            );
            let reset_creation_draft = shared
                .lock()
                .ok()
                .is_some_and(|st| st.selected_saved_profile_id.is_none());
            queue_saved_profile_action(
                &shared,
                PendingSavedProfileAction::Create {
                    name: name.text().trim().to_string(),
                    settings,
                    reset_creation_draft,
                },
            );
        });
    }
    {
        let shared = shared.clone();
        let name = saved_profile_name.clone();
        let platform = saved_profile_platform.clone();
        let charge_enabled = saved_profile_charge_enabled.clone();
        let charge_limit = saved_profile_charge_limit.clone();
        saved_profile_duplicate.connect_clicked(move |_| {
            let settings = saved_profile_form_settings(
                &shared,
                &platform,
                &charge_enabled,
                &charge_limit,
                true,
            );
            queue_saved_profile_action(
                &shared,
                PendingSavedProfileAction::Create {
                    name: name.text().trim().to_string(),
                    settings,
                    reset_creation_draft: false,
                },
            );
        });
    }
    {
        let shared = shared.clone();
        saved_profile_save.connect_clicked(move |_| {
            let profile = shared
                .lock()
                .ok()
                .and_then(|st| st.saved_profile_draft.clone());
            if let Some(profile) = profile {
                queue_saved_profile_action(&shared, PendingSavedProfileAction::Update(profile));
            }
        });
    }
    {
        let shared = shared.clone();
        saved_profile_delete.connect_clicked(move |_| {
            let Some(id) = shared
                .lock()
                .ok()
                .and_then(|st| st.selected_saved_profile_id.clone())
            else {
                return;
            };
            let dialog = adw::MessageDialog::new(
                None::<&gtk::Window>,
                Some("Delete saved profile?"),
                Some("This removes the saved preset only. It does not change current hardware state."),
            );
            dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete Profile")]);
            dialog.set_close_response("cancel");
            dialog.set_default_response(Some("cancel"));
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            let shared_delete = shared.clone();
            dialog.connect_response(Some("delete"), move |dialog, _| {
                queue_saved_profile_action(
                    &shared_delete,
                    PendingSavedProfileAction::Delete(id.clone()),
                );
                dialog.close();
            });
            dialog.connect_response(Some("cancel"), |dialog, _| dialog.close());
            dialog.present();
        });
    }
    {
        let shared = shared.clone();
        reset_settings_button.connect_clicked(move |_| {
            let dialog = adw::MessageDialog::new(
                None::<&gtk::Window>,
                Some("Reset all settings?"),
                Some("This resets only rog-helper's config.toml. It does not apply hardware controls or remove unrelated files."),
            );
            dialog.add_responses(&[("cancel", "Cancel"), ("reset", "Reset Settings")]);
            dialog.set_close_response("cancel");
            dialog.set_default_response(Some("cancel"));
            dialog.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
            let shared_reset = shared.clone();
            dialog.connect_response(Some("reset"), move |dialog, _| {
                if let Ok(mut st) = shared_reset.lock() {
                    st.pending_config_reset = true;
                }
                dialog.close();
            });
            dialog.connect_response(Some("cancel"), |dialog, _| dialog.close());
            dialog.present();
        });
    }
    {
        let gate = ExportGate::default();
        let button = export_settings_button.downgrade();
        let app = app.clone();
        let status = export_settings_status.clone();
        export_settings_button.connect_clicked(move |_| {
            let Some(button) = button.upgrade() else {
                return;
            };
            let Some(lease) = gate.start() else {
                return;
            };
            button.set_sensitive(false);
            let button_restore = RestoreExportButton(button);
            let app = app.clone();
            let status = status.clone();
            glib::MainContext::default().spawn_local(async move {
                let _button_restore = button_restore;
                hold_export_lease(
                    lease,
                    save_settings_backup_from_chooser(app.active_window(), status),
                )
                .await;
            });
        });
    }
    {
        let shared = shared.clone();
        let app = app.clone();
        quit_app_button.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                st.quit = true;
            }
            app.quit();
        });
    }
    {
        let shared = shared.clone();
        check_updates_button.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                if st.update_check_in_progress {
                    return;
                }
                st.pending_update_check = true;
                st.update_check_in_progress = true;
                st.update_state.status_text =
                    "Checking GitHub for the latest release...".to_string();
                st.update_state.last_result_text =
                    "Waiting for the latest release information from GitHub.".to_string();
                st.mark_render_dirty();
            }
        });
    }
    {
        let shared = shared.clone();
        let repository_url = app_metadata.repository_url.clone();
        update_action_button.connect_clicked(move |_| {
            let release_page_url = {
                let mut st = match shared.lock() {
                    Ok(st) => st,
                    Err(_) => return,
                };
                if st.update_check_in_progress {
                    return;
                }
                st.update_state.last_result_text =
                    format!("{UPDATE_SIGNATURE_REQUIRED_MESSAGE} Opening the latest release page for manual download.");
                st.mark_render_dirty();
                st.update_state.release_page_url.clone()
            };

            if let Some(url) = release_page_url_for_update(
                repository_url.as_deref(),
                release_page_url.as_deref(),
            ) {
                open_uri_with_feedback(
                    &shared,
                    url.as_str(),
                    "Unable to open the latest release page right now.",
                );
            } else if let Ok(mut st) = shared.lock() {
                st.pending_toast = Some(("Repository URL is not configured.".to_string(), true));
            }
        });
    }
    {
        let shared = shared.clone();
        let repository_url = app_metadata.repository_url.clone();
        open_source_button.connect_clicked(move |_| {
            if let Some(url) = repository_url.as_deref() {
                open_uri_with_feedback(&shared, url, "Unable to open the project repository.");
            } else if let Ok(mut st) = shared.lock() {
                st.pending_toast = Some(("Repository URL is not configured.".to_string(), true));
            }
        });
    }
    {
        let shared = shared.clone();
        let repository_url = app_metadata.repository_url.clone();
        support_button.connect_clicked(move |_| {
            if let Some(url) = repository_url.as_deref() {
                open_uri_with_feedback(&shared, url, "Unable to open the support repository page.");
            } else if let Ok(mut st) = shared.lock() {
                st.pending_toast = Some(("Repository URL is not configured.".to_string(), true));
            }
        });
    }
    {
        let shared = shared.clone();
        let issues_url = app_metadata.issues_url.clone();
        report_issue_button.connect_clicked(move |_| {
            if let Some(url) = issues_url.as_deref() {
                open_uri_with_feedback(&shared, url, "Unable to open the issue tracker.");
            } else if let Ok(mut st) = shared.lock() {
                st.pending_toast =
                    Some(("Issue reporting URL is not configured.".to_string(), true));
            }
        });
    }

    let about = clamped_scroller(&about_page);

    let lighting_page = page_container();
    lighting_page.append(&page_header_group(
        "Lighting",
        "Stage an effect locally, then apply one validated change through the detected backend.",
    ));
    let lighting_overview_group = adw::PreferencesGroup::builder()
        .title("Lighting Device")
        .description("Hardware identity and capabilities reported by the active backend.")
        .build();
    let lighting_device = pref_value_row(&lighting_overview_group, "Device", false);
    let lighting_backend = pref_value_row(&lighting_overview_group, "Backend", false);
    let lighting_current = pref_value_row(&lighting_overview_group, "Brightness", false);
    let lighting_mode = pref_value_row(&lighting_overview_group, "Mode", false);
    let lighting_rgb_current = pref_value_row(&lighting_overview_group, "RGB Colour", false);
    let lighting_rgb_capability = pref_value_row(&lighting_overview_group, "RGB control", false);
    let lighting_argb_capability = pref_value_row(
        &lighting_overview_group,
        "Addressable / multi-zone RGB",
        false,
    );
    let lighting_per_key_capability =
        pref_value_row(&lighting_overview_group, "Per-key RGB", false);

    let lighting_capability_banner = adw::Banner::new("Lighting support is being checked");
    lighting_capability_banner.add_css_class("compact-banner");
    lighting_capability_banner.set_revealed(true);
    lighting_page.append(&lighting_capability_banner);

    let lighting_device_group = adw::PreferencesGroup::builder()
        .title("ROG Keyboard")
        .description("Detected lighting target and control readiness.")
        .build();
    let lighting_device_backend = pref_value_row(&lighting_device_group, "Backend", false);
    let lighting_device_rgb = pref_value_row(&lighting_device_group, "RGB", false);
    let lighting_device_effects = pref_value_row(&lighting_device_group, "Effects", false);
    let lighting_device_control = pref_value_row(&lighting_device_group, "Control", false);
    lighting_page.append(&lighting_device_group);

    let lighting_draft = std::rc::Rc::new(std::cell::RefCell::new(None::<LightingDraft>));
    let lighting_baseline = std::rc::Rc::new(std::cell::RefCell::new(None::<LightingDraft>));
    let lighting_draft_identity =
        std::rc::Rc::new(std::cell::RefCell::new(None::<LightingControlIdentity>));
    let lighting_syncing = std::rc::Rc::new(std::cell::Cell::new(false));
    let preview_draw_draft = lighting_draft.clone();
    let lighting_preview = gtk::DrawingArea::new();
    lighting_preview.set_content_width(520);
    lighting_preview.set_content_height(210);
    lighting_preview.set_hexpand(true);
    lighting_preview.set_draw_func(move |_, ctx, width, height| {
        draw_keyboard_lighting_preview(ctx, width, height, preview_draw_draft.borrow().as_ref());
    });
    let preview_caption = gtk::Label::new(Some("Checking keyboard lighting topology…"));
    preview_caption.set_xalign(0.0);
    preview_caption.set_wrap(true);
    preview_caption.add_css_class("dim-label");
    let preview_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    preview_box.append(&lighting_preview);
    preview_box.append(&preview_caption);
    let lighting_preview_group = adw::PreferencesGroup::builder()
        .title("Keyboard Preview")
        .description("This preview is local. Hardware is written only when Apply is clicked.")
        .build();
    lighting_preview_group.add(&preview_box);
    lighting_page.append(&lighting_preview_group);

    let lighting_controls_group = adw::PreferencesGroup::builder().title("Controls").build();
    let mode_combo = gtk::ComboBoxText::new();
    mode_combo.set_sensitive(false);
    let mode_row = adw::ActionRow::builder().title("Lighting Mode").build();
    mode_row.add_suffix(&mode_combo);
    mode_row.set_activatable(false);
    lighting_controls_group.add(&mode_row);

    let brightness_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 3.0, 1.0);
    brightness_scale.set_hexpand(true);
    brightness_scale.set_draw_value(true);
    brightness_scale.set_value_pos(gtk::PositionType::Right);
    let brightness_row = adw::ActionRow::builder().title("Brightness").build();
    brightness_row.add_suffix(&brightness_scale);
    brightness_row.set_activatable(false);
    lighting_controls_group.add(&brightness_row);

    let rgb_button = gtk::ColorButton::new();
    rgb_button.set_use_alpha(false);
    rgb_button.set_title("Keyboard RGB");
    rgb_button.set_sensitive(false);
    let rgb_hex_entry = gtk::Entry::builder()
        .placeholder_text("#RRGGBB")
        .width_chars(9)
        .max_length(7)
        .build();
    rgb_hex_entry.add_css_class("monospace");
    let rgb_row = adw::ActionRow::builder()
        .title("Primary Colour")
        .subtitle("Checking whether RGB colour control is available.")
        .build();
    rgb_row.set_visible(false);
    rgb_row.add_suffix(&rgb_hex_entry);
    rgb_row.add_suffix(&rgb_button);
    rgb_row.set_activatable(false);
    lighting_controls_group.add(&rgb_row);

    let secondary_rgb_button = gtk::ColorButton::new();
    secondary_rgb_button.set_use_alpha(false);
    secondary_rgb_button.set_title("Secondary RGB colour");
    secondary_rgb_button.set_sensitive(false);
    let secondary_rgb_hex_entry = gtk::Entry::builder()
        .placeholder_text("#RRGGBB")
        .width_chars(9)
        .max_length(7)
        .build();
    secondary_rgb_hex_entry.add_css_class("monospace");
    let secondary_rgb_row = adw::ActionRow::builder()
        .title("Secondary Colour")
        .subtitle("Used only by the Breathe effect on supported hardware.")
        .build();
    secondary_rgb_row.set_visible(false);
    secondary_rgb_row.add_suffix(&secondary_rgb_hex_entry);
    secondary_rgb_row.add_suffix(&secondary_rgb_button);
    secondary_rgb_row.set_activatable(false);
    lighting_controls_group.add(&secondary_rgb_row);

    let speed_combo = gtk::ComboBoxText::new();
    speed_combo.set_sensitive(false);
    let speed_row = adw::ActionRow::builder()
        .title("Effect Speed")
        .subtitle("Speed is available only for effects that support it.")
        .build();
    speed_row.set_visible(false);
    speed_row.add_suffix(&speed_combo);
    speed_row.set_activatable(false);
    lighting_controls_group.add(&speed_row);

    let direction_combo = gtk::ComboBoxText::new();
    direction_combo.set_sensitive(false);
    let direction_row = adw::ActionRow::builder()
        .title("Direction")
        .subtitle("Direction applies only to Rainbow Wave.")
        .build();
    direction_row.set_visible(false);
    direction_row.add_suffix(&direction_combo);
    direction_row.set_activatable(false);
    lighting_controls_group.add(&direction_row);

    let zone_combo = gtk::ComboBoxText::new();
    zone_combo.set_sensitive(false);
    let zone_row = adw::ActionRow::builder()
        .title("Lighting Zone")
        .subtitle("Only zones reported by the selected backend are listed.")
        .build();
    zone_row.set_visible(false);
    zone_row.add_suffix(&zone_combo);
    zone_row.set_activatable(false);
    lighting_controls_group.add(&zone_row);

    let quick_colours = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    quick_colours.set_halign(gtk::Align::Start);
    let quick_colour_values = [
        ("Red", "#FF3B30"),
        ("Orange", "#FF9500"),
        ("Yellow", "#FFD60A"),
        ("Green", "#34C759"),
        ("Cyan", "#32D7E8"),
        ("Blue", "#0A84FF"),
        ("Purple", "#BF5AF2"),
        ("Pink", "#FF2D55"),
        ("White", "#FFFFFF"),
    ];
    for (name, value) in quick_colour_values {
        let swatch = lighting_quick_colour_button(name, value);
        let draft = lighting_draft.clone();
        let syncing = lighting_syncing.clone();
        let preview = lighting_preview.clone();
        let colour_button = rgb_button.clone();
        let hex_entry = rgb_hex_entry.clone();
        let shared = shared.clone();
        swatch.connect_clicked(move |_| {
            if syncing.get() {
                return;
            }
            if let Some(rgba) = rgb_hex_to_rgba(value) {
                colour_button.set_rgba(&rgba);
                hex_entry.set_text(value);
                if let Some(draft) = draft.borrow_mut().as_mut() {
                    draft.rgb_hex = value.to_string();
                }
                preview.queue_draw();
                mark_ui_render_dirty(&shared);
            }
        });
        quick_colours.append(&swatch);
    }
    let quick_colour_row = adw::ActionRow::builder()
        .title("Quick Colours")
        .subtitle("Preset swatches update the local preview only.")
        .build();
    quick_colour_row.add_suffix(&quick_colours);
    quick_colour_row.set_activatable(false);
    quick_colour_row.set_visible(false);
    lighting_controls_group.add(&quick_colour_row);

    let lighting_current_summary = gtk::Label::new(Some("Waiting for lighting state…"));
    lighting_current_summary.set_xalign(0.0);
    lighting_current_summary.set_wrap(true);
    let lighting_pending_summary = gtk::Label::new(Some("No pending changes"));
    lighting_pending_summary.set_xalign(0.0);
    lighting_pending_summary.set_wrap(true);
    lighting_pending_summary.add_css_class("accent");
    let summary_group = adw::PreferencesGroup::builder().title("Changes").build();
    let current_summary_row = adw::ActionRow::builder()
        .title("Current hardware state")
        .build();
    current_summary_row.add_suffix(&lighting_current_summary);
    current_summary_row.set_activatable(false);
    summary_group.add(&current_summary_row);
    let pending_summary_row = adw::ActionRow::builder().title("Pending").build();
    pending_summary_row.add_suffix(&lighting_pending_summary);
    pending_summary_row.set_activatable(false);
    summary_group.add(&pending_summary_row);

    let reset_lighting = gtk::Button::with_label("Reset");
    let apply_lighting = gtk::Button::with_label("Apply to Keyboard");
    apply_lighting.add_css_class("suggested-action");
    let apply_row = adw::ActionRow::builder().title("Apply Changes").build();
    apply_row.add_suffix(&reset_lighting);
    apply_row.add_suffix(&apply_lighting);
    apply_row.set_activatable(false);
    summary_group.add(&apply_row);
    lighting_page.append(&lighting_controls_group);
    lighting_page.append(&summary_group);
    let lighting_rgb_note = gtk::Label::new(Some(
        "RGB effects are not exposed by the current lighting backend.",
    ));
    lighting_rgb_note.set_xalign(0.0);
    lighting_rgb_note.set_wrap(true);
    lighting_rgb_note.add_css_class("dim-label");
    lighting_rgb_note.set_visible(false);
    lighting_page.append(&lighting_rgb_note);

    let lighting_status_group = adw::PreferencesGroup::builder().title("Status").build();
    let lighting_availability = pref_value_row(&lighting_status_group, "Availability", false);
    let lighting_last_action = pref_value_row(&lighting_status_group, "Last action", false);
    let copy_lighting_diagnostics = gtk::Button::with_label("Copy Diagnostics");
    let copy_lighting_row = adw::ActionRow::builder()
        .title("Lighting Diagnostics")
        .subtitle("Copy the local capability and backend report to the clipboard.")
        .build();
    copy_lighting_row.add_suffix(&copy_lighting_diagnostics);
    copy_lighting_row.set_activatable(false);
    lighting_status_group.add(&copy_lighting_row);
    lighting_page.append(&lighting_status_group);
    {
        let shared = shared.clone();
        copy_lighting_diagnostics.connect_clicked(move |_| {
            let Some(display) = gtk::gdk::Display::default() else {
                return;
            };
            let text = shared
                .lock()
                .ok()
                .and_then(|state| state.lighting.as_ref().map(lighting_diagnostics_text))
                .unwrap_or_else(|| "Lighting diagnostics are not available yet.".to_string());
            display.clipboard().set_text(&text);
        });
    }

    let lighting_backend_expander = gtk::Expander::new(Some("Backend details"));
    lighting_backend_expander.set_expanded(false);
    lighting_backend_expander.set_child(Some(&lighting_overview_group));
    let lighting_backend_container = adw::PreferencesGroup::builder()
        .description("Technical provider values are available when troubleshooting is needed.")
        .build();
    lighting_backend_container.add(&lighting_backend_expander);
    lighting_page.append(&lighting_backend_container);

    let lighting_unknown = FeatureAvailability::unknown();
    lighting_device.set_text(&lighting_placeholder_value(&lighting_unknown));
    lighting_backend.set_text(&feature_value_label(&lighting_unknown));
    lighting_current.set_text(&lighting_placeholder_value(&lighting_unknown));
    lighting_mode.set_text(&lighting_placeholder_value(&lighting_unknown));
    lighting_rgb_current.set_text(&lighting_placeholder_value(&lighting_unknown));
    lighting_rgb_capability.set_text("Checking support");
    lighting_argb_capability.set_text("Checking support");
    lighting_per_key_capability.set_text("Checking support");
    lighting_availability.set_text(&feature_value_label(&lighting_unknown));
    lighting_last_action.set_text(&lighting_last_action_text(None, &lighting_unknown));
    brightness_row.set_subtitle(&lighting_brightness_subtitle(None, &lighting_unknown));
    mode_row.set_subtitle(&lighting_mode_subtitle(None, &lighting_unknown));
    apply_row.set_subtitle(&lighting_apply_subtitle(None, &lighting_unknown));
    rgb_row.set_subtitle(&lighting_rgb_subtitle(None, &lighting_unknown));

    {
        let shared = shared.clone();
        let draft = lighting_draft.clone();
        apply_lighting.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                let Some(lighting) = st.lighting.clone() else {
                    return;
                };
                let Some(draft) = draft.borrow().clone() else {
                    return;
                };
                st.pending_lighting = Some(draft.to_pending(&lighting));
                if lighting.supports_brightness {
                    let _ = st.keyboard_brightness_edit.begin_apply();
                }
                st.lighting_apply_in_progress = true;
                st.lighting_error = None;
                st.mark_render_dirty();
            }
        });
    }

    {
        let draft = lighting_draft.clone();
        let syncing = lighting_syncing.clone();
        let lighting_preview = lighting_preview.clone();
        let rgb_hex_entry = rgb_hex_entry.clone();
        let shared = shared.clone();
        rgb_button.connect_color_set(move |button| {
            if syncing.get() {
                return;
            }
            let value = rgba_to_hex(&button.rgba());
            rgb_hex_entry.set_text(&value);
            if let Some(draft) = draft.borrow_mut().as_mut() {
                draft.rgb_hex = value;
            }
            lighting_preview.queue_draw();
            mark_ui_render_dirty(&shared);
        });
    }
    {
        let draft = lighting_draft.clone();
        let syncing = lighting_syncing.clone();
        let lighting_preview = lighting_preview.clone();
        let rgb_button = rgb_button.clone();
        let shared = shared.clone();
        rgb_hex_entry.connect_changed(move |entry| {
            if syncing.get() {
                return;
            }
            let value = entry.text().to_string();
            if let Some(rgba) = rgb_hex_to_rgba(&value) {
                entry.remove_css_class("error");
                rgb_button.set_rgba(&rgba);
                if let Some(draft) = draft.borrow_mut().as_mut() {
                    draft.rgb_hex = value.to_ascii_uppercase();
                }
                lighting_preview.queue_draw();
            } else {
                entry.add_css_class("error");
            }
            mark_ui_render_dirty(&shared);
        });
    }
    {
        let draft = lighting_draft.clone();
        let syncing = lighting_syncing.clone();
        let secondary_entry = secondary_rgb_hex_entry.clone();
        let lighting_preview = lighting_preview.clone();
        let shared = shared.clone();
        secondary_rgb_button.connect_color_set(move |button| {
            if syncing.get() {
                return;
            }
            let value = rgba_to_hex(&button.rgba());
            secondary_entry.set_text(&value);
            if let Some(draft) = draft.borrow_mut().as_mut() {
                draft.secondary_rgb_hex = value;
            }
            lighting_preview.queue_draw();
            mark_ui_render_dirty(&shared);
        });
    }
    {
        let draft = lighting_draft.clone();
        let syncing = lighting_syncing.clone();
        let secondary_button = secondary_rgb_button.clone();
        let lighting_preview = lighting_preview.clone();
        let shared = shared.clone();
        secondary_rgb_hex_entry.connect_changed(move |entry| {
            if syncing.get() {
                return;
            }
            let value = entry.text().to_string();
            if let Some(rgba) = rgb_hex_to_rgba(&value) {
                entry.remove_css_class("error");
                secondary_button.set_rgba(&rgba);
                if let Some(draft) = draft.borrow_mut().as_mut() {
                    draft.secondary_rgb_hex = value.to_ascii_uppercase();
                }
                lighting_preview.queue_draw();
            } else {
                entry.add_css_class("error");
            }
            mark_ui_render_dirty(&shared);
        });
    }
    {
        let draft = lighting_draft.clone();
        let syncing = lighting_syncing.clone();
        let shared = shared.clone();
        brightness_scale.connect_value_changed(move |scale| {
            if !syncing.get() {
                if let Some(draft) = draft.borrow_mut().as_mut() {
                    draft.brightness = scale.value().round().max(0.0) as u64;
                }
                if let Ok(mut state) = shared.lock() {
                    state
                        .keyboard_brightness_edit
                        .set_user_draft(scale.value().round().max(0.0) as u64);
                }
                mark_ui_render_dirty(&shared);
            }
        });
    }
    {
        let shared = shared.clone();
        let draft = lighting_draft.clone();
        let syncing = lighting_syncing.clone();
        let preview = lighting_preview.clone();
        let secondary_rgb_row = secondary_rgb_row.clone();
        let speed_row = speed_row.clone();
        let direction_row = direction_row.clone();
        mode_combo.connect_changed(move |combo| {
            let selected_mode = combo.active_id().map(|value| value.to_string());
            let lighting = shared.lock().ok().and_then(|state| state.lighting.clone());
            let Some(lighting) = lighting else {
                secondary_rgb_row.set_visible(false);
                speed_row.set_visible(false);
                direction_row.set_visible(false);
                return;
            };
            let mode = selected_mode.as_deref().unwrap_or(&lighting.mode);
            if !syncing.get() {
                if let Some(draft) = draft.borrow_mut().as_mut() {
                    draft.mode = mode.to_string();
                }
                preview.queue_draw();
                mark_ui_render_dirty(&shared);
            }
            secondary_rgb_row.set_visible(
                lighting.supports_rgb && lighting_mode_supports_secondary_colour(mode),
            );
            speed_row.set_visible(
                lighting.supports_speed
                    && !lighting.supported_speeds.is_empty()
                    && lighting_mode_supports_speed(mode),
            );
            direction_row.set_visible(
                !lighting.supported_directions.is_empty() && lighting_mode_supports_direction(mode),
            );
        });
    }
    for combo in [&speed_combo, &direction_combo, &zone_combo] {
        let draft = lighting_draft.clone();
        let syncing = lighting_syncing.clone();
        let speed_combo = speed_combo.clone();
        let direction_combo = direction_combo.clone();
        let zone_combo = zone_combo.clone();
        let shared = shared.clone();
        combo.connect_changed(move |_| {
            if syncing.get() {
                return;
            }
            if let Some(draft) = draft.borrow_mut().as_mut() {
                draft.speed = speed_combo.active_id().map(|value| value.to_string());
                draft.direction = direction_combo.active_id().map(|value| value.to_string());
                draft.zone = zone_combo.active_id().map(|value| value.to_string());
            }
            mark_ui_render_dirty(&shared);
        });
    }
    {
        let baseline = lighting_baseline.clone();
        let draft = lighting_draft.clone();
        let syncing = lighting_syncing.clone();
        let preview = lighting_preview.clone();
        let brightness_scale = brightness_scale.clone();
        let mode_combo = mode_combo.clone();
        let rgb_button = rgb_button.clone();
        let secondary_rgb_button = secondary_rgb_button.clone();
        let rgb_hex_entry = rgb_hex_entry.clone();
        let secondary_rgb_hex_entry = secondary_rgb_hex_entry.clone();
        let speed_combo = speed_combo.clone();
        let direction_combo = direction_combo.clone();
        let zone_combo = zone_combo.clone();
        let shared = shared.clone();
        reset_lighting.connect_clicked(move |_| {
            let Some(value) = baseline.borrow().clone() else {
                return;
            };
            syncing.set(true);
            set_lighting_controls_from_draft(
                &value,
                &brightness_scale,
                &mode_combo,
                &rgb_button,
                &secondary_rgb_button,
                &rgb_hex_entry,
                &secondary_rgb_hex_entry,
                &speed_combo,
                &direction_combo,
                &zone_combo,
            );
            *draft.borrow_mut() = Some(value);
            syncing.set(false);
            preview.queue_draw();
            mark_ui_render_dirty(&shared);
        });
    }

    let lighting = clamped_scroller(&lighting_page);

    let fans_root = gtk::Box::new(gtk::Orientation::Vertical, 20);
    fans_root.add_css_class("fans-page");
    fans_root.set_margin_top(20);
    fans_root.set_margin_bottom(28);
    fans_root.set_margin_start(24);
    fans_root.set_margin_end(24);

    let fans_header = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let fans_pills = gtk::FlowBox::new();
    fans_pills.set_selection_mode(gtk::SelectionMode::None);
    fans_pills.set_min_children_per_line(1);
    fans_pills.set_max_children_per_line(4);
    fans_pills.set_column_spacing(8);
    fans_pills.set_row_spacing(8);
    let fan_backend_label = fans_status_pill("backend: checking");
    let fan_count_label = fans_status_pill("0 RPM endpoints detected");
    let fan_mode_label = fans_status_pill("Checking mode");
    let fan_mapping_label = fans_status_pill("Mapping OK");
    fans_pills.insert(&fan_backend_label, -1);
    fans_pills.insert(&fan_count_label, -1);
    fans_pills.insert(&fan_mode_label, -1);
    fans_pills.insert(&fan_mapping_label, -1);
    fans_header.append(&page_header(
        "Cooling",
        "Temperatures, live fan RPM, backend status, and safe controls when supported.",
    ));
    fans_header.append(&fans_pills);
    fans_root.append(&fans_header);

    let fans_banner = adw::Banner::new("Fan control is capability-dependent");
    fans_banner.add_css_class("fans-warning-banner");
    fans_banner.set_revealed(true);
    fans_banner.set_button_label(Some("Review Access"));
    fans_root.append(&fans_banner);
    {
        let stack = stack.clone();
        fans_banner.connect_button_clicked(move |_| {
            stack.set_visible_child_name("setup");
        });
    }

    let hero = gtk::Box::new(gtk::Orientation::Vertical, 14);
    hero.add_css_class("fans-hero");
    let gauge_row = gtk::FlowBox::new();
    gauge_row.add_css_class("fans-gauge-row");
    gauge_row.set_selection_mode(gtk::SelectionMode::None);
    gauge_row.set_min_children_per_line(1);
    gauge_row.set_max_children_per_line(2);
    gauge_row.set_column_spacing(16);
    gauge_row.set_row_spacing(16);
    let gpu_temp_gauge = TempGauge::new("GPU", GaugeAccent::Blue);
    let cpu_temp_gauge = TempGauge::new("CPU", GaugeAccent::Magenta);
    gpu_temp_gauge.set_speed_metrics("Core Clock", None, Some("Memory Clock"), None);
    cpu_temp_gauge.set_speed_metrics("Avg Clock", None, None, None);
    let gpu_gauge_card = build_fans_gauge_card(&gpu_temp_gauge);
    let cpu_gauge_card = build_fans_gauge_card(&cpu_temp_gauge);
    gauge_row.insert(&cpu_gauge_card, -1);
    gauge_row.insert(&gpu_gauge_card, -1);
    hero.append(&gauge_row);

    let mode_panel = gtk::Box::new(gtk::Orientation::Vertical, 10);
    mode_panel.add_css_class("fan-control-panel");
    mode_panel.add_css_class("fans-cooling-mode-card");
    let mode_title = gtk::Label::new(Some("Cooling Mode"));
    mode_title.set_xalign(0.0);
    mode_title.add_css_class("title-3");
    let fan_last_action_label = gtk::Label::new(Some("No fan action applied in this session."));
    fan_last_action_label.set_xalign(0.0);
    fan_last_action_label.set_wrap(true);
    fan_last_action_label.add_css_class("fan-panel-note");
    let fan_guardian_label = gtk::Label::new(Some(
        "Thermal guardian status is unavailable; hardware safety state is unknown.",
    ));
    fan_guardian_label.set_xalign(0.0);
    fan_guardian_label.set_wrap(true);
    fan_guardian_label.add_css_class("fan-panel-note");
    mode_panel.append(&mode_title);
    mode_panel.append(&fan_guardian_label);
    mode_panel.append(&fan_last_action_label);
    hero.append(&mode_panel);

    let hero_fans_flow = gtk::FlowBox::new();
    hero_fans_flow.add_css_class("fans-rotor-grid");
    hero_fans_flow.set_selection_mode(gtk::SelectionMode::None);
    hero_fans_flow.set_min_children_per_line(1);
    hero_fans_flow.set_max_children_per_line(4);
    hero_fans_flow.set_column_spacing(12);
    hero_fans_flow.set_row_spacing(12);
    let hero_fan_slots = (0..3)
        .map(|_| {
            let slot = build_fan_visual_slot();
            hero_fans_flow.insert(&slot.root, -1);
            slot
        })
        .collect::<Vec<_>>();
    hero.append(&hero_fans_flow);
    let additional_fan_sensors = gtk::Label::new(None);
    additional_fan_sensors.set_xalign(0.0);
    additional_fan_sensors.set_wrap(true);
    additional_fan_sensors.add_css_class("dim-label");
    additional_fan_sensors.set_visible(false);
    hero.append(&additional_fan_sensors);
    fans_root.append(&hero);

    let fans_controls = gtk::Box::new(gtk::Orientation::Vertical, 12);
    fans_controls.add_css_class("fan-control-panel");
    let controls_title = gtk::Label::new(Some("Safe Controls"));
    controls_title.set_xalign(0.0);
    controls_title.add_css_class("title-3");
    let controls_hint = gtk::Label::new(Some(
        "Fan RPM telemetry is available, but manual controls need a writable fan-control endpoint confirmed by rog-helperd.",
    ));
    controls_hint.set_xalign(0.0);
    controls_hint.set_wrap(true);
    controls_hint.add_css_class("dim-label");
    fans_controls.append(&controls_title);
    fans_controls.append(&controls_hint);

    let fan_mode_combo = gtk::ComboBoxText::new();
    style_combo_control(&fan_mode_combo);
    for mode in ["Auto / BIOS Default", "Manual", "Curve", "Full Speed Boost"] {
        fan_mode_combo.append(Some(mode), mode);
    }
    fan_mode_combo.set_active_id(Some("Auto / BIOS Default"));
    fan_mode_combo.set_sensitive(false);
    fan_mode_combo.set_tooltip_text(Some(
        "Mode selection is unavailable because no writable fan-control endpoint was confirmed.",
    ));
    let fan_sync_switch = gtk::Switch::new();
    fan_sync_switch.set_valign(gtk::Align::Center);
    fan_sync_switch.set_active(app_settings.controls.fan_sync_enabled);
    fan_sync_switch.set_tooltip_text(Some(
        "Sync fans is unavailable until more than one controllable fan is detected.",
    ));
    {
        let shared = shared.clone();
        fan_sync_switch.connect_state_set(move |_, enabled| {
            if let Ok(mut st) = shared.lock() {
                st.fan_sync_edit.set_user_draft(enabled);
                if let Some(enabled) = st.fan_sync_edit.begin_apply() {
                    st.pending_fan_action = Some(PendingFanAction::Sync(enabled));
                }
                st.action_error = None;
                st.mark_render_dirty();
            }
            glib::Propagation::Proceed
        });
    }

    let fan_manual_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 5.0);
    style_scale_control(&fan_manual_scale);
    fan_manual_scale.set_draw_value(true);
    fan_manual_scale.set_value_pos(gtk::PositionType::Right);
    fan_manual_scale.set_value(60.0);
    fan_manual_scale.set_sensitive(false);
    fan_manual_scale.set_tooltip_text(Some(
        "Manual fan speed is unavailable because no writable fan-control endpoint was confirmed.",
    ));
    let fan_manual_apply = gtk::Button::with_label("Apply");
    style_apply_button(&fan_manual_apply);
    fan_manual_apply.set_sensitive(false);
    fan_manual_apply.set_tooltip_text(Some(
        "Manual fan speed is unavailable because no writable fan-control endpoint was confirmed.",
    ));
    let fan_manual_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    style_inline_control_box(&fan_manual_box);
    fan_manual_box.append(&fan_manual_scale);
    fan_manual_box.append(&fan_manual_apply);
    {
        let shared = shared.clone();
        let fan_manual_scale = fan_manual_scale.clone();
        fan_manual_apply.connect_clicked(move |_| {
            let percent = fan_manual_scale.value().round().clamp(0.0, 100.0) as u8;
            let needs_ack = shared
                .lock()
                .map(|st| !st.settings.ui.fan_warning_acknowledged)
                .unwrap_or(true);
            if needs_ack {
                let dialog = adw::MessageDialog::new(
                    None::<&gtk::Window>,
                    Some("Manual fan control"),
                    Some("Manual fan control may increase noise, reduce cooling if configured incorrectly, or be overridden by firmware. Use Auto mode if you are unsure."),
                );
                dialog.add_responses(&[
                    ("cancel", "Cancel"),
                    ("apply", "Enable Manual Control"),
                ]);
                dialog.set_close_response("cancel");
                dialog.set_default_response(Some("cancel"));
                let shared_apply = shared.clone();
                dialog.connect_response(Some("apply"), move |d, _| {
                    let _ = persist_settings_change(&shared_apply, |settings| {
                        settings.ui.fan_warning_acknowledged = true;
                    });
                    if let Ok(mut st) = shared_apply.lock() {
                        st.pending_fan_action = Some(PendingFanAction::ManualPercent {
                            fan_id: String::new(),
                            percent,
                        });
                        st.action_error = None;
                    }
                    d.close();
                });
                dialog.connect_response(Some("cancel"), |d, _| d.close());
                dialog.present();
            } else if let Ok(mut st) = shared.lock() {
                st.pending_fan_action = Some(PendingFanAction::ManualPercent {
                    fan_id: String::new(),
                    percent,
                });
                st.action_error = None;
            }
        });
    }

    let fans_boost_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    style_inline_control_box(&fans_boost_box);
    let fan_boost_5 = gtk::Button::with_label("5 min");
    let fan_boost_10 = gtk::Button::with_label("10 min");
    let fan_boost_15 = gtk::Button::with_label("15 min");
    let fan_stop_boost = gtk::Button::with_label("Recover boost");
    for button in [&fan_boost_5, &fan_boost_10, &fan_boost_15, &fan_stop_boost] {
        style_apply_button(button);
        button.set_sensitive(false);
        button.set_tooltip_text(Some(
            "Boost is unavailable because manual percentage fan control is not supported by the active backend.",
        ));
        fans_boost_box.append(button);
    }
    for (button, duration_seconds) in [
        (fan_boost_5.clone(), 300_u64),
        (fan_boost_10.clone(), 600_u64),
        (fan_boost_15.clone(), 900_u64),
    ] {
        let shared = shared.clone();
        button.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                st.pending_fan_action = Some(PendingFanAction::Boost {
                    fan_id: String::new(),
                    duration_seconds,
                });
                st.action_error = None;
            }
        });
    }
    {
        let shared = shared.clone();
        fan_stop_boost.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                if fan_boost_recovery_available(&st.fan_state) {
                    st.pending_fan_action = Some(PendingFanAction::Auto {
                        fan_id: String::new(),
                    });
                    st.action_error = None;
                }
            }
        });
    }

    let fan_auto_button = gtk::Button::with_label("Return to Auto");
    style_apply_button(&fan_auto_button);
    fan_auto_button.set_tooltip_text(Some(
        "Emergency recovery is available only while the Guardian reports an armed recovery marker.",
    ));
    let fan_auto_status_label = gtk::Label::new(Some(
        "Routine Auto requests are disabled. Guardian recovery is marker-scoped.",
    ));
    fan_auto_status_label.set_xalign(0.0);
    fan_auto_status_label.set_wrap(true);
    let fan_copy_diag_button = gtk::Button::with_label("Copy fan diagnostics");
    style_apply_button(&fan_copy_diag_button);
    let fans_action_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    style_inline_control_box(&fans_action_box);
    fans_action_box.append(&fan_auto_status_label);
    fans_action_box.append(&fan_auto_button);
    fans_action_box.append(&fan_copy_diag_button);
    let fan_rows = build_fan_action_rows(
        &fans_controls,
        &fan_mode_combo,
        &fan_sync_switch,
        &fan_manual_box,
        &fans_boost_box,
        &fans_action_box,
    );
    let [fan_mode_row, fan_sync_row, fan_manual_row, fan_boost_row, _] = fan_rows.rows;
    {
        let shared = shared.clone();
        fan_auto_button.connect_clicked(move |_| {
            if let Ok(mut st) = shared.lock() {
                if fan_auto_action_available(
                    &st.fan_state.fans,
                    None,
                    st.fan_state.guardian_status.as_ref(),
                ) {
                    st.pending_fan_action = Some(PendingFanAction::Auto {
                        fan_id: String::new(),
                    });
                    st.action_error = None;
                }
            }
        });
    }
    {
        let shared = shared.clone();
        fan_copy_diag_button.connect_clicked(move |_| {
            let Some(display) = gtk::gdk::Display::default() else {
                return;
            };
            let text = shared
                .lock()
                .map(|st| fan_state_diagnostics_text(&st.fan_state))
                .unwrap_or_else(|_| "Fan diagnostics unavailable".to_string());
            display.clipboard().set_text(&text);
        });
    }
    fans_root.append(&fans_controls);

    let thermal_history_range = Rc::new(std::cell::Cell::new(60_u64));
    let thermal_history_group = gtk::Box::new(gtk::Orientation::Vertical, 10);
    thermal_history_group.add_css_class("fan-control-panel");
    let thermal_history_title = gtk::Label::new(Some("Thermal history"));
    thermal_history_title.set_xalign(0.0);
    thermal_history_title.add_css_class("title-3");
    let thermal_history_stats_label = gtk::Label::new(Some("Session statistics unavailable."));
    thermal_history_stats_label.set_xalign(0.0);
    thermal_history_stats_label.set_wrap(true);
    thermal_history_stats_label.add_css_class("dim-label");
    let thermal_history_selection_help = gtk::Label::new(Some(
        "Select up to 3 additional available temperature sensors. CPU/GPU and recognized CPU/GPU/Mid RPM series have priority within the 8-series D-Bus budget.",
    ));
    thermal_history_selection_help.set_xalign(0.0);
    thermal_history_selection_help.set_wrap(true);
    thermal_history_selection_help.add_css_class("dim-label");
    let thermal_history_range_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let thermal_history_range_label = gtk::Label::new(Some("Time range"));
    thermal_history_range_label.set_xalign(0.0);
    let thermal_history_range_combo = gtk::ComboBoxText::new();
    style_combo_control(&thermal_history_range_combo);
    for (seconds, label) in [
        (60, "1 minute"),
        (300, "5 minutes"),
        (900, "15 minutes"),
        (3600, "1 hour"),
    ] {
        thermal_history_range_combo.append(Some(&seconds.to_string()), label);
    }
    thermal_history_range_combo.set_active_id(Some("60"));
    {
        let range = thermal_history_range.clone();
        let shared = shared.clone();
        thermal_history_range_combo.connect_changed(move |combo| {
            if let Some(seconds) = combo.active_id().and_then(|id| id.parse::<u64>().ok()) {
                range.set(seconds);
                if let Ok(mut state) = shared.lock() {
                    state.mark_render_dirty();
                }
            }
        });
    }
    thermal_history_range_row.append(&thermal_history_range_label);
    thermal_history_range_row.append(&thermal_history_range_combo);
    let thermal_history_grid = gtk::FlowBox::new();
    thermal_history_grid.set_selection_mode(gtk::SelectionMode::None);
    thermal_history_grid.set_min_children_per_line(1);
    thermal_history_grid.set_max_children_per_line(2);
    thermal_history_grid.set_homogeneous(true);
    thermal_history_grid.set_row_spacing(12);
    thermal_history_grid.set_column_spacing(12);
    let cooling_cpu_history_graph =
        HistoryGraph::new("CPU temperature", 30.0, 100.0, "°C", (0.24, 0.76, 0.67));
    let cooling_gpu_history_graph =
        HistoryGraph::new("GPU temperature", 30.0, 100.0, "°C", (0.68, 0.48, 0.96));
    let cooling_cpu_fan_history_graph =
        HistoryGraph::new("CPU fan RPM", 0.0, 6000.0, "RPM", (0.25, 0.68, 0.92));
    let cooling_gpu_fan_history_graph =
        HistoryGraph::new("GPU fan RPM", 0.0, 6000.0, "RPM", (0.52, 0.62, 0.94));
    let cooling_mid_fan_history_graph =
        HistoryGraph::new("Mid fan RPM", 0.0, 6000.0, "RPM", (0.68, 0.62, 0.42));
    let cooling_selected_history_graphs = (0..rog_core::MAX_SELECTED_THERMAL_HISTORY_SENSORS)
        .map(|index| {
            let graph = HistoryGraph::new(
                &format!("Additional temperature {}", index + 1),
                0.0,
                120.0,
                "°C",
                (0.44, 0.70, 0.48),
            );
            graph.set_content_height(150);
            graph.widget().set_visible(false);
            graph
        })
        .collect::<Vec<_>>();
    cooling_cpu_history_graph.set_content_height(150);
    cooling_gpu_history_graph.set_content_height(150);
    cooling_cpu_fan_history_graph.set_content_height(150);
    cooling_gpu_fan_history_graph.set_content_height(150);
    cooling_mid_fan_history_graph.set_content_height(150);
    thermal_history_grid.insert(cooling_cpu_history_graph.widget(), -1);
    thermal_history_grid.insert(cooling_gpu_history_graph.widget(), -1);
    thermal_history_grid.insert(cooling_cpu_fan_history_graph.widget(), -1);
    thermal_history_grid.insert(cooling_gpu_fan_history_graph.widget(), -1);
    thermal_history_grid.insert(cooling_mid_fan_history_graph.widget(), -1);
    for graph in &cooling_selected_history_graphs {
        thermal_history_grid.insert(graph.widget(), -1);
    }
    thermal_history_group.append(&thermal_history_title);
    thermal_history_group.append(&thermal_history_stats_label);
    thermal_history_group.append(&thermal_history_range_row);
    thermal_history_group.append(&thermal_history_grid);
    thermal_history_group.append(&thermal_history_selection_help);
    fans_root.append(&thermal_history_group);

    let advanced_sensors = gtk::Expander::new(Some("Advanced thermal sensors"));
    let advanced_sensors_list = gtk::ListBox::new();
    advanced_sensors_list.set_selection_mode(gtk::SelectionMode::None);
    advanced_sensors_list.add_css_class("boxed-list");
    let rendered_thermal_sensor_rows = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
    let thermal_sensor_controls = Rc::new(RefCell::new(HashMap::<
        String,
        (adw::ActionRow, gtk::CheckButton),
    >::new()));
    let thermal_sensor_selection_syncing = Rc::new(std::cell::Cell::new(false));
    advanced_sensors.set_child(Some(&advanced_sensors_list));
    advanced_sensors.set_expanded(false);
    fans_root.append(&advanced_sensors);

    let thermal_diagnostics = gtk::Expander::new(Some("Recent thermal diagnostics"));
    let thermal_diagnostics_list = gtk::ListBox::new();
    thermal_diagnostics_list.set_selection_mode(gtk::SelectionMode::None);
    thermal_diagnostics_list.add_css_class("boxed-list");
    let rendered_thermal_diagnostics = Rc::new(RefCell::new(Vec::<ThermalDiagnosticEvent>::new()));
    thermal_diagnostics.set_child(Some(&thermal_diagnostics_list));
    thermal_diagnostics.set_expanded(false);
    fans_root.append(&thermal_diagnostics);

    let curve_card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    curve_card.add_css_class("fan-curve-card");
    let curve_title = gtk::Label::new(Some("Fan Curve Preview"));
    curve_title.set_xalign(0.0);
    curve_title.add_css_class("title-3");
    let curve_status = gtk::Label::new(Some("Fan curve editing is not available on this backend."));
    curve_status.set_xalign(0.0);
    curve_status.set_wrap(true);
    curve_status.add_css_class("dim-label");
    let curve_channel_tabs = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    curve_channel_tabs.set_halign(gtk::Align::Start);
    let curve_cpu_tab = gtk::ToggleButton::with_label("CPU");
    let curve_gpu_tab = gtk::ToggleButton::with_label("GPU");
    let curve_mid_tab = gtk::ToggleButton::with_label("Mid");
    curve_gpu_tab.set_group(Some(&curve_cpu_tab));
    curve_mid_tab.set_group(Some(&curve_cpu_tab));
    for tab in [&curve_cpu_tab, &curve_gpu_tab, &curve_mid_tab] {
        tab.set_visible(false);
        curve_channel_tabs.append(tab);
    }
    let curve_preview = CurvePreview::new();
    let curve_target_fan = Rc::new(RefCell::new(None::<String>));
    let curve_drafts = Rc::new(RefCell::new(HashMap::<String, (Vec<(u8, u8)>, bool)>::new()));
    let curve_baselines = Rc::new(RefCell::new(HashMap::<String, Vec<(u8, u8)>>::new()));
    let curve_dirty = Rc::new(std::cell::Cell::new(false));
    let curve_valid = Rc::new(std::cell::Cell::new(true));
    let curve_writable = Rc::new(std::cell::Cell::new(false));
    let curve_apply_pending = Rc::new(RefCell::new(None::<(String, Vec<(u8, u8)>)>));
    let curve_context = gtk::Label::new(Some("Select a mapped fan curve."));
    curve_context.set_xalign(0.0);
    curve_context.set_wrap(true);
    curve_context.add_css_class("dim-label");
    let curve_apply_result = gtk::Label::new(Some("No curve change submitted in this session."));
    curve_apply_result.set_xalign(0.0);
    curve_apply_result.set_wrap(true);
    curve_apply_result.add_css_class("dim-label");
    let curve_temp_inputs = Rc::new(
        (0..8)
            .map(|_| gtk::SpinButton::with_range(30.0, 100.0, 1.0))
            .collect::<Vec<_>>(),
    );
    let curve_duty_inputs = Rc::new(
        (0..8)
            .map(|_| gtk::SpinButton::with_range(0.0, 100.0, 1.0))
            .collect::<Vec<_>>(),
    );
    for (index, (temp, duty)) in curve_temp_inputs
        .iter()
        .zip(curve_duty_inputs.iter())
        .enumerate()
    {
        temp.set_value([35.0, 45.0, 55.0, 65.0, 75.0, 85.0, 90.0, 95.0][index]);
        duty.set_value([15.0, 25.0, 35.0, 50.0, 70.0, 90.0, 100.0, 100.0][index]);
    }
    let curve_source = gtk::Label::new(Some("Draft source: Balanced preset"));
    curve_source.set_xalign(0.0);
    curve_source.add_css_class("dim-label");
    let curve_points = gtk::Label::new(Some(&fan_curve_points_text(&curve_preview.points())));
    curve_points.set_xalign(0.0);
    curve_points.set_wrap(true);
    curve_points.add_css_class("monospace");
    let curve_presets = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let curve_quiet = gtk::Button::with_label("Quiet");
    let curve_balanced = gtk::Button::with_label("Balanced");
    let curve_performance = gtk::Button::with_label("Performance");
    let curve_import = gtk::Button::with_label("Import Current");
    for button in [
        &curve_quiet,
        &curve_balanced,
        &curve_performance,
        &curve_import,
    ] {
        style_apply_button(button);
        button.set_sensitive(false);
        curve_presets.append(button);
    }
    let curve_actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    curve_actions.set_halign(gtk::Align::End);
    let curve_apply = gtk::Button::with_label("Apply curve");
    let curve_reset = gtk::Button::with_label("Reset Draft");
    let curve_auto = gtk::Button::with_label("Restore Auto / BIOS");
    for button in [&curve_apply, &curve_reset, &curve_auto] {
        style_apply_button(button);
        button.set_sensitive(false);
        button.set_tooltip_text(Some(
            "Fan curve editing is unavailable on the active fan backend.",
        ));
        curve_actions.append(button);
    }
    curve_auto.set_tooltip_text(Some(
        "This routine request sends no reset command only when CPU, GPU, and Mid all report driver Auto. If recovery is armed, the helper uses marker-scoped emergency recovery regardless of cached modes. Driver readback does not independently verify firmware state.",
    ));
    curve_card.append(&curve_title);
    curve_card.append(&curve_status);
    curve_card.append(&curve_channel_tabs);
    curve_card.append(&curve_context);
    curve_card.append(&curve_source);
    curve_card.append(&curve_presets);
    let curve_editor = gtk::Grid::new();
    curve_editor.set_column_spacing(8);
    curve_editor.set_row_spacing(4);
    curve_editor.attach(&gtk::Label::new(Some("Point")), 0, 0, 1, 1);
    curve_editor.attach(&gtk::Label::new(Some("Temperature (°C)")), 1, 0, 1, 1);
    curve_editor.attach(&gtk::Label::new(Some("Fan duty (%)")), 2, 0, 1, 1);
    for index in 0_usize..8 {
        curve_editor.attach(
            &gtk::Label::new(Some(&format!("{}", index + 1))),
            0,
            (index + 1) as i32,
            1,
            1,
        );
        curve_editor.attach(&curve_temp_inputs[index], 1, (index + 1) as i32, 1, 1);
        curve_editor.attach(&curve_duty_inputs[index], 2, (index + 1) as i32, 1, 1);
    }
    let curve_columns = gtk::FlowBox::new();
    curve_columns.set_selection_mode(gtk::SelectionMode::None);
    curve_columns.set_min_children_per_line(1);
    curve_columns.set_max_children_per_line(2);
    curve_columns.set_row_spacing(8);
    curve_columns.set_column_spacing(12);
    curve_columns.set_homogeneous(false);
    curve_columns.set_hexpand(true);
    let editor_column = gtk::Box::new(gtk::Orientation::Vertical, 8);
    editor_column.set_hexpand(true);
    editor_column.append(&curve_editor);
    let graph_column = gtk::Box::new(gtk::Orientation::Vertical, 8);
    graph_column.set_hexpand(true);
    graph_column.append(curve_preview.widget());
    graph_column.append(&curve_points);
    curve_columns.insert(&editor_column, -1);
    curve_columns.insert(&graph_column, -1);
    curve_card.append(&curve_columns);
    curve_card.append(&curve_apply_result);
    let curve_validation =
        gtk::Label::new(Some("Draft structure is valid; hardware is unchanged."));
    curve_validation.set_xalign(0.0);
    curve_validation.set_wrap(true);
    curve_validation.add_css_class("dim-label");
    curve_card.append(&curve_validation);
    curve_card.append(&curve_actions);
    fans_root.append(&curve_card);
    let curve_syncing = Rc::new(std::cell::Cell::new(false));
    {
        let preview = curve_preview.clone();
        let points_label = curve_points.clone();
        let validation_label = curve_validation.clone();
        let temps = curve_temp_inputs.clone();
        let duties = curve_duty_inputs.clone();
        let target = curve_target_fan.clone();
        let drafts = curve_drafts.clone();
        let baselines = curve_baselines.clone();
        let dirty = curve_dirty.clone();
        let valid = curve_valid.clone();
        let writable = curve_writable.clone();
        let apply = curve_apply.clone();
        let source = curve_source.clone();
        let syncing = curve_syncing.clone();
        let shared = shared.clone();
        let refresh = Rc::new(move |index: usize| {
            if syncing.get() {
                return;
            }
            let points = temps
                .iter()
                .zip(duties.iter())
                .map(|(temp, duty)| (temp.value_as_int() as u8, duty.value_as_int() as u8))
                .collect::<Vec<_>>();
            let requested = points[index];
            let mut bounded = points;
            move_curve_point(&mut bounded, index, requested.0, requested.1);
            syncing.set(true);
            for (index, (temp, duty)) in bounded.iter().enumerate() {
                if temps[index].value_as_int() != i32::from(*temp) {
                    temps[index].set_value(f64::from(*temp));
                }
                if duties[index].value_as_int() != i32::from(*duty) {
                    duties[index].set_value(f64::from(*duty));
                }
            }
            syncing.set(false);
            let points = bounded;
            preview.set_points(points.clone());
            points_label.set_text(&fan_curve_points_text(&points));
            let validation = validate_ui_fan_curve(&points);
            valid.set(validation.is_ok());
            validation_label.set_text(&match validation {
                Ok(()) => "Draft structure is valid; hardware is unchanged.".to_string(),
                Err(error) => format!("Invalid draft: {error}"),
            });
            let is_dirty = target
                .borrow()
                .as_ref()
                .and_then(|fan_id| baselines.borrow().get(fan_id).cloned())
                .as_deref()
                .is_none_or(|baseline| fan_curve_draft_is_dirty(&points, Some(baseline)));
            dirty.set(is_dirty);
            if let Some(fan_id) = target.borrow().as_ref() {
                drafts
                    .borrow_mut()
                    .insert(fan_id.clone(), (points, is_dirty));
            }
            source.set_text(if is_dirty {
                "Draft source: edited locally; hardware is unchanged"
            } else {
                "Draft matches current readback; no Apply is needed"
            });
            apply.set_sensitive(fan_curve_apply_enabled(
                writable.get(),
                dirty.get(),
                valid.get(),
            ));
            mark_ui_render_dirty(&shared);
        });
        for (index, input) in curve_temp_inputs.iter().enumerate() {
            let refresh = refresh.clone();
            input.connect_value_changed(move |_| refresh(index));
        }
        for (index, input) in curve_duty_inputs.iter().enumerate() {
            let refresh = refresh.clone();
            input.connect_value_changed(move |_| refresh(index));
        }
    }
    {
        let temps = curve_temp_inputs.clone();
        let duties = curve_duty_inputs.clone();
        let syncing = curve_syncing.clone();
        let points_label = curve_points.clone();
        let validation_label = curve_validation.clone();
        let target = curve_target_fan.clone();
        let drafts = curve_drafts.clone();
        let baselines = curve_baselines.clone();
        let dirty = curve_dirty.clone();
        let valid = curve_valid.clone();
        let writable = curve_writable.clone();
        let apply = curve_apply.clone();
        let source = curve_source.clone();
        let shared = shared.clone();
        curve_preview.connect_points_changed(move |points| {
            if points.len() != 8 {
                return;
            }
            syncing.set(true);
            for (index, (temp, duty)) in points.iter().enumerate() {
                temps[index].set_value(f64::from(*temp));
                duties[index].set_value(f64::from(*duty));
            }
            syncing.set(false);
            points_label.set_text(&fan_curve_points_text(&points));
            let validation = validate_ui_fan_curve(&points);
            valid.set(validation.is_ok());
            validation_label.set_text(&match validation {
                Ok(()) => "Draft structure is valid; hardware is unchanged.".to_string(),
                Err(error) => format!("Invalid draft: {error}"),
            });
            let is_dirty = target
                .borrow()
                .as_ref()
                .and_then(|fan_id| baselines.borrow().get(fan_id).cloned())
                .as_deref()
                .is_none_or(|baseline| fan_curve_draft_is_dirty(&points, Some(baseline)));
            dirty.set(is_dirty);
            if let Some(fan_id) = target.borrow().as_ref() {
                drafts
                    .borrow_mut()
                    .insert(fan_id.clone(), (points, is_dirty));
            }
            source.set_text(if is_dirty {
                "Draft source: edited locally; hardware is unchanged"
            } else {
                "Draft matches current readback; no Apply is needed"
            });
            apply.set_sensitive(fan_curve_apply_enabled(
                writable.get(),
                dirty.get(),
                valid.get(),
            ));
            mark_ui_render_dirty(&shared);
        });
    }
    for (tab, fan_id) in [
        (curve_cpu_tab.clone(), "asus-wmi:cpu"),
        (curve_gpu_tab.clone(), "asus-wmi:gpu"),
        (curve_mid_tab.clone(), "asus-wmi:mid"),
    ] {
        let shared = shared.clone();
        let target = curve_target_fan.clone();
        let drafts = curve_drafts.clone();
        let baselines = curve_baselines.clone();
        let dirty = curve_dirty.clone();
        let preview = curve_preview.clone();
        let temps = curve_temp_inputs.clone();
        let duties = curve_duty_inputs.clone();
        let points_label = curve_points.clone();
        let source = curve_source.clone();
        let validation_label = curve_validation.clone();
        let valid = curve_valid.clone();
        let apply = curve_apply.clone();
        let writable = curve_writable.clone();
        let syncing = curve_syncing.clone();
        tab.connect_toggled(move |button| {
            if !button.is_active() || target.borrow().as_deref() == Some(fan_id) {
                return;
            }
            let stored = drafts.borrow().get(fan_id).cloned();
            let (points, is_dirty) = stored.unwrap_or_else(|| {
                let current = shared
                    .lock()
                    .ok()
                    .and_then(|state| {
                        state
                            .fan_state
                            .fans
                            .iter()
                            .find(|fan| fan.id == fan_id)
                            .and_then(|fan| fan.curve_readback.as_ref())
                            .and_then(fan_curve_points_from_readback)
                    })
                    .unwrap_or_else(|| fan_curve_preset("balanced"));
                drafts
                    .borrow_mut()
                    .insert(fan_id.to_string(), (current.clone(), false));
                baselines
                    .borrow_mut()
                    .insert(fan_id.to_string(), current.clone());
                (current, false)
            });
            *target.borrow_mut() = Some(fan_id.to_string());
            dirty.set(is_dirty);
            syncing.set(true);
            for (index, (temp, duty)) in points.iter().take(8).enumerate() {
                temps[index].set_value(f64::from(*temp));
                duties[index].set_value(f64::from(*duty));
            }
            syncing.set(false);
            preview.set_points(points.clone());
            points_label.set_text(&fan_curve_points_text(&points));
            let result = validate_ui_fan_curve(&points);
            valid.set(result.is_ok());
            validation_label.set_text(&match result {
                Ok(()) => "Draft structure is valid; hardware is unchanged.".to_string(),
                Err(error) => format!("Imported/current draft is not safe to apply: {error}"),
            });
            source.set_text(if is_dirty {
                "Draft source: saved local edits for this fan (not applied)"
            } else {
                "Draft source: current backend curve or conservative local template"
            });
            apply.set_sensitive(fan_curve_apply_enabled(
                writable.get(),
                is_dirty,
                valid.get(),
            ));
            mark_ui_render_dirty(&shared);
        });
    }
    {
        let shared = shared.clone();
        let preview = curve_preview.clone();
        let target_fan = curve_target_fan.clone();
        let validation_label = curve_validation.clone();
        let apply_pending = curve_apply_pending.clone();
        let dirty = curve_dirty.clone();
        let apply_button = curve_apply.clone();
        curve_apply.connect_clicked(move |_| {
            if !dirty.get() || apply_pending.borrow().is_some() {
                return;
            }
            if let Ok(mut state) = shared.lock() {
                let points = preview.points();
                if let Err(error) = validate_ui_fan_curve(&points) {
                    state.action_error = Some(format!("Invalid fan-curve draft: {error}"));
                    validation_label.set_text(&format!("Invalid draft: {error}"));
                    state.mark_render_dirty();
                    return;
                }
                let fan_id = target_fan
                    .borrow()
                    .clone()
                    .or_else(|| {
                        state
                            .fan_state
                            .fans
                            .iter()
                            .find(|fan| {
                                fan.fan_write_policy.custom_curve_authorized && fan.controllable
                            })
                            .map(|fan| fan.id.clone())
                    })
                    .filter(|id| {
                        state.fan_state.fans.iter().any(|fan| {
                            fan.id == *id
                                && fan.fan_write_policy.custom_curve_authorized
                                && fan.controllable
                        })
                    });
                if let Some(fan_id) = fan_id {
                    state.pending_fan_action = Some(PendingFanAction::Curve {
                        fan_id: fan_id.clone(),
                        points: points.clone(),
                    });
                    *apply_pending.borrow_mut() = Some((fan_id, points));
                    apply_button.set_sensitive(false);
                    state.fan_curve_apply_confirmed = None;
                    dirty.set(true);
                    state.pending_toast = Some((
                        "Curve submitted; waiting for backend readback confirmation.".to_string(),
                        false,
                    ));
                    state.action_error = None;
                    state.mark_render_dirty();
                }
            }
        });
    }
    for (button, name) in [
        (curve_quiet.clone(), "quiet"),
        (curve_balanced.clone(), "balanced"),
        (curve_performance.clone(), "performance"),
    ] {
        let preview = curve_preview.clone();
        let source = curve_source.clone();
        let points_label = curve_points.clone();
        let target_fan = curve_target_fan.clone();
        let drafts = curve_drafts.clone();
        let baselines = curve_baselines.clone();
        let dirty = curve_dirty.clone();
        let valid = curve_valid.clone();
        let writable = curve_writable.clone();
        let apply = curve_apply.clone();
        let temps = curve_temp_inputs.clone();
        let duties = curve_duty_inputs.clone();
        let syncing = curve_syncing.clone();
        let shared = shared.clone();
        button.connect_clicked(move |_| {
            let points = fan_curve_preset(name);
            syncing.set(true);
            preview.set_points(points.clone());
            for (index, (temp, duty)) in points.iter().enumerate() {
                temps[index].set_value(f64::from(*temp));
                duties[index].set_value(f64::from(*duty));
            }
            syncing.set(false);
            let is_dirty = target_fan
                .borrow()
                .as_ref()
                .and_then(|fan_id| baselines.borrow().get(fan_id).cloned())
                .as_deref()
                .is_none_or(|baseline| fan_curve_draft_is_dirty(&points, Some(baseline)));
            if let Some(fan_id) = target_fan.borrow().as_ref() {
                drafts
                    .borrow_mut()
                    .insert(fan_id.clone(), (points.clone(), is_dirty));
            }
            dirty.set(is_dirty);
            valid.set(validate_ui_fan_curve(&points).is_ok());
            apply.set_sensitive(fan_curve_apply_enabled(
                writable.get(),
                dirty.get(),
                valid.get(),
            ));
            source.set_text(&format!("Draft source: {} preset", fan_preset_label(name)));
            points_label.set_text(&fan_curve_points_text(&points));
            mark_ui_render_dirty(&shared);
        });
    }
    {
        let shared = shared.clone();
        let preview = curve_preview.clone();
        let source = curve_source.clone();
        let points_label = curve_points.clone();
        let target_fan = curve_target_fan.clone();
        let temps = curve_temp_inputs.clone();
        let duties = curve_duty_inputs.clone();
        let validation_label = curve_validation.clone();
        let drafts = curve_drafts.clone();
        let baselines = curve_baselines.clone();
        let dirty = curve_dirty.clone();
        let valid = curve_valid.clone();
        let writable = curve_writable.clone();
        let apply = curve_apply.clone();
        let syncing = curve_syncing.clone();
        let shared_for_refresh = shared.clone();
        curve_import.connect_clicked(move |_| {
            let selected = target_fan.borrow().clone();
            let imported = shared.lock().ok().and_then(|state| {
                state
                    .fan_state
                    .fans
                    .iter()
                    .find(|fan| selected.as_deref().is_some_and(|id| fan.id == id))
                    .and_then(|fan| fan.curve_readback.as_ref().map(|curve| (fan.id.clone(), curve)))
                    .and_then(|(fan_id, curve)| {
                        Some((fan_id, curve.enable_mode, fan_curve_points_from_readback(curve)?))
                    })
            });
            if let Some((fan_id, enable_mode, points)) = imported {
                syncing.set(true);
                let numeric_fields_represent_points = points.len() == 8
                    && points.iter().all(|(temp, duty)| {
                        (30..=100).contains(temp) && *duty <= 100
                    });
                if numeric_fields_represent_points {
                    for (index, (temp, duty)) in points.iter().enumerate() {
                        temps[index].set_value(f64::from(*temp));
                        duties[index].set_value(f64::from(*duty));
                    }
                } else {
                    preview.set_points(points.clone());
                    points_label.set_text(&fan_curve_points_text(&points));
                }
                syncing.set(false);
                *target_fan.borrow_mut() = Some(fan_id.clone());
                let curve_valid = validate_ui_fan_curve(&points).is_ok();
                let is_dirty = baselines
                    .borrow()
                    .get(&fan_id)
                    .is_none_or(|baseline| {
                        fan_curve_draft_is_dirty(&points, Some(baseline))
                    });
                drafts
                    .borrow_mut()
                    .insert(fan_id.clone(), (points.clone(), is_dirty));
                dirty.set(is_dirty);
                valid.set(curve_valid);
                apply.set_sensitive(fan_curve_apply_enabled(
                    writable.get(),
                    is_dirty,
                    curve_valid,
                ));
                validation_label.set_text(&match validate_ui_fan_curve(&points) {
                    Ok(()) => "Imported draft is valid; hardware is unchanged.".to_string(),
                    Err(error) if numeric_fields_represent_points => {
                        format!("Imported curve is not safe to apply: {error}")
                    }
                    Err(error) => format!(
                        "Imported curve cannot be represented by bounded editor fields ({error}); raw values remain visible in the point summary and graph."
                    ),
                });
                source.set_text(&format!(
                    "Draft source: current backend curve ({fan_id}, enable mode {enable_mode}); importing did not write hardware"
                ));
                points_label.set_text(&fan_curve_points_text(&points));
                mark_ui_render_dirty(&shared_for_refresh);
            }
        });
    }
    {
        let preview = curve_preview.clone();
        let source = curve_source.clone();
        let points_label = curve_points.clone();
        let target_fan = curve_target_fan.clone();
        let temps = curve_temp_inputs.clone();
        let duties = curve_duty_inputs.clone();
        let drafts = curve_drafts.clone();
        let baselines = curve_baselines.clone();
        let dirty = curve_dirty.clone();
        let valid = curve_valid.clone();
        let writable = curve_writable.clone();
        let apply = curve_apply.clone();
        let syncing = curve_syncing.clone();
        let shared = shared.clone();
        curve_reset.connect_clicked(move |_| {
            let points = fan_curve_preset("balanced");
            syncing.set(true);
            preview.set_points(points.clone());
            for (index, (temp, duty)) in points.iter().enumerate() {
                temps[index].set_value(f64::from(*temp));
                duties[index].set_value(f64::from(*duty));
            }
            syncing.set(false);
            let is_dirty = target_fan
                .borrow()
                .as_ref()
                .and_then(|fan_id| baselines.borrow().get(fan_id).cloned())
                .as_deref()
                .is_none_or(|baseline| fan_curve_draft_is_dirty(&points, Some(baseline)));
            if let Some(fan_id) = target_fan.borrow().as_ref() {
                drafts
                    .borrow_mut()
                    .insert(fan_id.clone(), (points.clone(), is_dirty));
            }
            dirty.set(is_dirty);
            valid.set(validate_ui_fan_curve(&points).is_ok());
            apply.set_sensitive(fan_curve_apply_enabled(
                writable.get(),
                dirty.get(),
                valid.get(),
            ));
            source.set_text("Draft source: Balanced preset (draft reset only; hardware unchanged)");
            points_label.set_text(&fan_curve_points_text(&points));
            mark_ui_render_dirty(&shared);
        });
    }
    {
        let shared = shared.clone();
        let target = curve_target_fan.clone();
        curve_auto.connect_clicked(move |_| {
            let Some(fan_id) = target.borrow().clone() else {
                return;
            };
            if let Ok(mut state) = shared.lock() {
                if state
                    .fan_state
                    .fans
                    .iter()
                    .any(|fan| fan.id == fan_id && fan_auto_recovery_available(fan))
                    && fan_auto_action_available(
                        &state.fan_state.fans,
                        Some(&fan_id),
                        state.fan_state.guardian_status.as_ref(),
                    )
                {
                    state.pending_fan_action = Some(PendingFanAction::Auto { fan_id });
                    state.action_error = None;
                    state.mark_render_dirty();
                }
            }
        });
    }

    let fan_cards_title = gtk::Label::new(Some("Detected Fans"));
    fan_cards_title.set_xalign(0.0);
    fan_cards_title.add_css_class("title-3");
    fans_root.append(&fan_cards_title);

    let fan_cards_flow = gtk::FlowBox::new();
    fan_cards_flow.set_selection_mode(gtk::SelectionMode::None);
    fan_cards_flow.set_min_children_per_line(1);
    fan_cards_flow.set_max_children_per_line(2);
    fan_cards_flow.set_column_spacing(12);
    fan_cards_flow.set_row_spacing(12);
    let fan_card_slots = (0..8)
        .map(|_| {
            let slot = build_fan_card_slot();
            fan_cards_flow.insert(&slot.root, -1);
            slot
        })
        .collect::<Vec<_>>();
    fans_root.append(&fan_cards_flow);

    let fan_cards_buffer = gtk::TextBuffer::new(None);
    fan_cards_buffer.set_text("Loading fan state...");
    let fan_cards_view = gtk::TextView::with_buffer(&fan_cards_buffer);
    fan_cards_view.set_editable(false);
    fan_cards_view.set_cursor_visible(false);
    fan_cards_view.set_wrap_mode(gtk::WrapMode::WordChar);
    fan_cards_view.add_css_class("monospace");
    let fan_cards_scroll = gtk::ScrolledWindow::new();
    fan_cards_scroll.set_min_content_height(260);
    fan_cards_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    fan_cards_scroll.set_child(Some(&fan_cards_view));
    let diagnostics_expander = gtk::Expander::new(Some("Show fan diagnostics"));
    diagnostics_expander.add_css_class("fan-diagnostics-box");
    diagnostics_expander.set_expanded(false);
    diagnostics_expander.set_child(Some(&fan_cards_scroll));
    diagnostics_expander.connect_expanded_notify(|expander| {
        expander.set_label(Some(if expander.is_expanded() {
            "Hide fan diagnostics"
        } else {
            "Show fan diagnostics"
        }));
    });
    fans_root.append(&diagnostics_expander);

    let fans = clamped_scroller(&fans_root);

    stack.add_titled_with_icon(&dash, Some("dashboard"), "Dashboard", ICON_DASHBOARD);
    stack.add_titled_with_icon(&cpu_view, Some("cpu"), "CPU", ICON_CPU);
    stack.add_titled_with_icon(&gpu, Some("gpu"), "GPU", ICON_GPU);
    stack.add_titled_with_icon(&battery, Some("battery"), "Battery", ICON_BATTERY);
    stack.add_titled_with_icon(&ram, Some("ram"), "Memory", ICON_RAM);
    let storage_page = StoragePage::new({
        let shared = shared.clone();
        move || {
            if let Ok(mut state) = shared.lock() {
                state.pending_storage_diagnostics = true;
            }
        }
    });
    stack.add_titled_with_icon(
        storage_page.widget(),
        Some("storage"),
        "Storage",
        ICON_STORAGE,
    );
    stack.add_titled_with_icon(&lighting, Some("lighting"), "Lighting", ICON_LIGHTING);
    stack.add_titled_with_icon(&fans, Some("fans"), "Cooling", ICON_FANS);
    stack.add_titled_with_icon(&setup, Some("setup"), "Setup & Access", ICON_DIAGNOSTICS);
    stack.add_titled_with_icon(&settings, Some("settings"), "Settings", ICON_SETTINGS);
    stack.add_titled_with_icon(&diag, Some("diagnostics"), "Diagnostics", ICON_DIAGNOSTICS);
    stack.add_titled_with_icon(&about, Some("about"), "About", ICON_ABOUT);
    let connection_status = gtk::Label::new(Some("Connecting…"));
    let navigation_items = [
        NavigationItem {
            name: "dashboard",
            label: "Dashboard",
            icon: ICON_DASHBOARD,
        },
        NavigationItem {
            name: "cpu",
            label: "CPU",
            icon: ICON_CPU,
        },
        NavigationItem {
            name: "gpu",
            label: "GPU",
            icon: ICON_GPU,
        },
        NavigationItem {
            name: "battery",
            label: "Battery",
            icon: ICON_BATTERY,
        },
        NavigationItem {
            name: "ram",
            label: "Memory",
            icon: ICON_RAM,
        },
        NavigationItem {
            name: "storage",
            label: "Storage",
            icon: ICON_STORAGE,
        },
        NavigationItem {
            name: "lighting",
            label: "Lighting",
            icon: ICON_LIGHTING,
        },
        NavigationItem {
            name: "fans",
            label: "Cooling",
            icon: ICON_FANS,
        },
        NavigationItem {
            name: "setup",
            label: "Setup & Access",
            icon: ICON_DIAGNOSTICS,
        },
        NavigationItem {
            name: "settings",
            label: "Settings",
            icon: ICON_SETTINGS,
        },
        NavigationItem {
            name: "diagnostics",
            label: "Diagnostics",
            icon: ICON_DIAGNOSTICS,
        },
        NavigationItem {
            name: "about",
            label: "About",
            icon: ICON_ABOUT,
        },
    ];
    let view = shell::build_shell(&stack, &connection_status, &navigation_items, APP_ICON_NAME);
    stack.set_visible_child_name("dashboard");

    let toast_overlay = adw::ToastOverlay::new();
    toast_overlay.set_child(Some(&view));

    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("rog-helper")
        .default_width(1180)
        .default_height(800)
        .build();
    win.set_icon_name(Some(APP_ICON_NAME));
    win.set_content(Some(&toast_overlay));
    shortcuts::install(&win, &shared);

    let click_shared = shared.clone();
    let interaction_click = gtk::GestureClick::new();
    interaction_click.connect_pressed(move |_, _, _, _| {
        mark_window_interacted(&click_shared);
    });
    win.add_controller(interaction_click);
    let key_shared = shared.clone();
    let interaction_key = gtk::EventControllerKey::new();
    interaction_key.set_propagation_phase(gtk::PropagationPhase::Capture);
    interaction_key.connect_key_pressed(move |_, _, _, _| {
        mark_window_interacted(&key_shared);
        glib::Propagation::Proceed
    });
    win.add_controller(interaction_key);

    {
        let stack = stack.clone();
        win.connect_maximized_notify(move |window| {
            debug!(
                maximized = window.is_maximized(),
                width = window.width(),
                height = window.height(),
                default_width = window.default_width(),
                default_height = window.default_height(),
                visible_page = stack.visible_child_name().as_deref().unwrap_or("unknown"),
                "top-level window maximize state changed"
            );
        });
    }

    let app_keepalive = app.hold();
    {
        let shared = shared.clone();
        let app_clone = app.clone();
        win.connect_close_request(move |window| {
            let _keepalive = &app_keepalive;
            handle_window_close(window, &shared, &app_clone)
        });
    }

    win.present();

    {
        let stack = stack.clone();
        warning_banner.connect_button_clicked(move |_| {
            stack.set_visible_child_name("setup");
        });
    }
    {
        let stack = stack.clone();
        open_diagnostics_button.connect_clicked(move |_| {
            stack.set_visible_child_name("diagnostics");
        });
    }

    // Periodically refresh UI from the background thread state.
    let shared_clone = shared.clone();
    let win_clone = win.clone();
    let app_clone = app.clone();
    let stack_clone = stack.clone();
    let toast_overlay_clone = toast_overlay.clone();
    let update_check_available = app_metadata.repository_url.is_some();
    let last_supported_modes = std::rc::Rc::new(std::cell::RefCell::<Vec<String>>::new(Vec::new()));
    let last_supported_speeds =
        std::rc::Rc::new(std::cell::RefCell::<Vec<String>>::new(Vec::new()));
    let last_supported_directions =
        std::rc::Rc::new(std::cell::RefCell::<Vec<String>>::new(Vec::new()));
    let last_supported_zones = std::rc::Rc::new(std::cell::RefCell::<Vec<String>>::new(Vec::new()));
    let last_gpu_supported_modes =
        std::rc::Rc::new(std::cell::RefCell::<Vec<String>>::new(Vec::new()));
    let last_cpu_governors = std::rc::Rc::new(std::cell::RefCell::<Vec<String>>::new(Vec::new()));
    let last_cpu_epp = std::rc::Rc::new(std::cell::RefCell::<Vec<String>>::new(Vec::new()));
    let last_rendered_revision = std::rc::Rc::new(std::cell::Cell::new(None::<u64>));
    let mut thermal_notification_engine = ThermalNotificationEngine::default();
    let last_lighting_apply_success = std::rc::Rc::new(std::cell::Cell::new(0_u64));
    let last_dashboard_layout = std::rc::Rc::new(std::cell::Cell::new(None::<DashboardLayout>));
    let last_fan_layout = std::rc::Rc::new(std::cell::Cell::new(None::<FanLayout>));
    let detail_fan_rows_ref = detail_fan_rows.clone();
    let details_fan_group_ref = details_fan_group.clone();
    let fan_animation_rotors = hero_fan_slots
        .iter()
        .map(|slot| slot.rotor.clone())
        .chain(fan_card_slots.iter().map(|slot| slot.rotor.clone()))
        .collect::<Vec<_>>();
    let fan_animation_last = std::rc::Rc::new(std::cell::RefCell::new(SystemTime::now()));
    {
        let fan_animation_last = fan_animation_last.clone();
        let window = win.clone();
        let stack = stack.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            if !window.is_mapped() || stack.visible_child_name().as_deref() != Some("fans") {
                *fan_animation_last.borrow_mut() = SystemTime::now();
                return glib::ControlFlow::Continue;
            }
            let now = SystemTime::now();
            let delta = now
                .duration_since(*fan_animation_last.borrow())
                .unwrap_or_default()
                .as_secs_f64()
                .clamp(0.0, 0.10);
            *fan_animation_last.borrow_mut() = now;
            let reduced_motion = gtk::Settings::default()
                .map(|settings| !settings.is_gtk_enable_animations())
                .unwrap_or(false);
            for rotor in &fan_animation_rotors {
                rotor.tick(delta, reduced_motion);
            }
            glib::ControlFlow::Continue
        });
    }
    let mut rendered_saved_profiles = Vec::new();
    let mut rendered_automation_profiles = [Vec::new(), Vec::new(), Vec::new()];
    {
        let shared = shared.clone();
        let row = close_behavior_row.clone();
        let previous = std::rc::Rc::new(std::cell::Cell::new(None::<TrayAvailability>));
        glib::timeout_add_local(Duration::from_millis(500), move || {
            let availability = shared
                .lock()
                .map(|state| state.tray_window.availability())
                .unwrap_or(TrayAvailability::Unknown);
            if previous.get() != Some(availability) {
                row.set_subtitle(match availability {
                    TrayAvailability::Unknown | TrayAvailability::RegistrationPending => {
                        "Checking system tray availability."
                    }
                    TrayAvailability::Registered => "Choose what the window close button does.",
                    TrayAvailability::WatcherUnavailable
                    | TrayAvailability::HostUnavailable
                    | TrayAvailability::HostDisconnected
                    | TrayAvailability::RegistrationFailed => {
                        "System tray unavailable. The main window will remain visible."
                    }
                });
                previous.set(Some(availability));
            }
            glib::ControlFlow::Continue
        });
    }
    glib::timeout_add_local(Duration::from_millis(250), move || {
        let layout_changed = (dash.width() > 0
            && last_dashboard_layout.get() != Some(dashboard_layout(dash.width())))
            || (fans_root.width() > 0
                && last_fan_layout.get() != Some(fan_layout(fans_root.width())));
        let pending_ui_work = shared_clone
            .lock()
            .map(|state| {
                state.quit
                    || state.show_window
                    || state.hide_window
                    || state.pending_tray_navigation.is_some()
                    || state.pending_toast.is_some()
                    || state.pending_open_link.is_some()
                    || last_rendered_revision.get() != Some(state.render_revision)
            })
            .unwrap_or(true);
        if !pending_ui_work && !layout_changed {
            return glib::ControlFlow::Continue;
        }
        let (
            telemetry,
            storage,
            storage_diagnostics,
            cpu,
            cpu_caps,
            cpu_usage_history,
            cpu_temp_history,
            gpu_temp_history,
            gpu_usage_history,
            memory_usage_history,
            caps,
            caps_text,
            setup_status,
            setup_assistant_report,
            privileged_status,
            daemon_identity,
            setup_refreshing,
            daemon_restart_in_progress,
            warnings,
            profile,
            gpu_mode,
            battery_limit,
            battery_limit_edit,
            keyboard_brightness_edit,
            cpu_turbo_edit,
            cpu_power_mode_edit,
            cpu_freq_limits_edit,
            cpu_governor_edit,
            cpu_epp_edit,
            profile_edit,
            gpu_mode_edit,
            fan_sync_edit,
            lighting,
            fan_state,
            lighting_error_txt,
            lighting_apply_in_progress,
            lighting_apply_success_revision,
            action_error_txt,
            update_state,
            update_check_in_progress,
            pending_open_link,
            daemon_error,
            settings,
            automation_status,
            display_snapshot,
            display_draft_rate,
            display_action_in_progress,
            selected_saved_profile_id,
            saved_profile_draft,
            saved_profile_charge_limit_value,
            saved_profile_creation_draft,
            saved_profile_action_in_progress,
            show_window,
            hide_window,
            pending_tray_navigation,
            pending_toast,
            quit,
            render_revision,
        ) = {
            let mut st = match shared_clone.lock() {
                Ok(st) => st,
                Err(_) => return glib::ControlFlow::Continue,
            };
            let show_window = st.show_window;
            st.show_window = false;
            if show_window {
                st.tray_window.window_shown();
            }
            let hide_window = st.hide_window;
            st.hide_window = false;
            let pending_tray_navigation = take_tray_navigation_request(&mut st);
            let pending_toast = st.pending_toast.take();
            (
                st.telemetry.clone(),
                st.storage.clone(),
                st.storage_diagnostics.clone(),
                st.cpu.clone(),
                st.cpu_caps.clone(),
                st.cpu_usage_history.clone(),
                st.cpu_temp_history.clone(),
                st.gpu_temp_history.clone(),
                st.gpu_usage_history.clone(),
                st.memory_usage_history.clone(),
                st.caps.clone(),
                st.caps_text.clone(),
                st.setup_status.clone(),
                st.setup_assistant_report.clone(),
                st.privileged_status.clone(),
                st.daemon_identity.clone(),
                st.setup_refreshing,
                st.daemon_restart_in_progress,
                st.warnings.clone(),
                st.profile.clone(),
                st.gpu_mode.clone(),
                st.battery_limit,
                st.battery_limit_edit.clone(),
                st.keyboard_brightness_edit.clone(),
                st.cpu_turbo_edit.clone(),
                st.cpu_power_mode_edit.clone(),
                st.cpu_freq_limits_edit.clone(),
                st.cpu_governor_edit.clone(),
                st.cpu_epp_edit.clone(),
                st.profile_edit.clone(),
                st.gpu_mode_edit.clone(),
                st.fan_sync_edit.clone(),
                st.lighting.clone(),
                st.fan_state.clone(),
                st.lighting_error.clone(),
                st.lighting_apply_in_progress,
                st.lighting_apply_success_revision,
                st.action_error.clone(),
                st.update_state.clone(),
                st.update_check_in_progress,
                st.pending_open_link.take(),
                st.daemon_error.clone(),
                st.settings.clone(),
                st.automation_status.clone(),
                st.display_snapshot.clone(),
                st.display_draft_rate,
                st.display_action_in_progress,
                st.selected_saved_profile_id.clone(),
                st.saved_profile_draft.clone(),
                st.saved_profile_charge_limit_value,
                st.saved_profile_creation_draft.clone(),
                st.saved_profile_action_in_progress,
                show_window,
                hide_window,
                pending_tray_navigation,
                pending_toast,
                st.quit,
                st.render_revision,
            )
        };

        if let Some(request) = pending_tray_navigation {
            let page_id = match request {
                TrayNavigationRequest::Page(page) => page.id(),
                TrayNavigationRequest::About => "about",
            };
            stack_clone.set_visible_child_name(page_id);
        }
        if show_window {
            apply_window_effect(&win_clone, WindowEffect::Restore);
        } else if hide_window {
            apply_window_effect(&win_clone, WindowEffect::Hide);
        }
        if let Some((msg, is_error)) = pending_toast {
            let toast = adw::Toast::new(&msg);
            toast.set_timeout(if is_error { 4 } else { 2 });
            toast_overlay_clone.add_toast(toast);
        }
        if let Some(open_link) = pending_open_link {
            open_uri_with_feedback(&shared_clone, &open_link.url, &open_link.error_message);
        }

        if quit {
            app_clone.quit();
            return glib::ControlFlow::Break;
        }

        if let Some(telemetry) = telemetry.as_ref() {
            if let Some(notification) = thermal_notification_engine.observe(
                telemetry,
                &settings.thermal_notifications,
                now_ms(),
                Instant::now(),
            ) {
                let desktop_notification = gtk::gio::Notification::new(&notification.title);
                desktop_notification.set_body(Some(&notification.body));
                app_clone.send_notification(Some(notification.id), &desktop_notification);
            }
        } else {
            thermal_notification_engine.invalidate();
        }

        update_dashboard_flow_layout(
            dash.width(),
            &primary_metrics_grid,
            &secondary_metrics_grid,
            &current_mode_flow,
            &quick_performance_grid,
            &cockpit_middle_grid,
            &live_performance_grid,
            &cockpit_lower_grid,
            &last_dashboard_layout,
        );
        let horizontal_margin = if dashboard_layout(dash.width()) == DashboardLayout::Narrow {
            16
        } else {
            24
        };
        dash_root.set_margin_start(horizontal_margin);
        dash_root.set_margin_end(horizontal_margin);
        update_fan_flow_layout(
            fans_root.width(),
            &fans_root,
            &fans_pills,
            &gauge_row,
            &hero_fans_flow,
            &fan_cards_flow,
            &last_fan_layout,
        );
        if last_rendered_revision.get() == Some(render_revision) {
            return glib::ControlFlow::Continue;
        }
        last_rendered_revision.set(Some(render_revision));
        storage_page.update(storage.as_ref(), storage_diagnostics.as_ref(), now_ms());
        let (storage_count, storage_subtitle) = storage_ui::dashboard_summary(storage.as_ref());
        nvme_card.set_value(storage_count);
        nvme_card.set_unit(None);
        nvme_card.set_subtitle(Some(&storage_subtitle));
        storage_dashboard_item.set_visible(settings.dashboard.show_nvme);
        let storage_temp = storage
            .as_ref()
            .filter(|snapshot| {
                snapshot
                    .sampled_at_ms
                    .is_some_and(|sampled| now_ms().saturating_sub(sampled) <= 10_000)
            })
            .and_then(|snapshot| {
                snapshot
                    .drives
                    .iter()
                    .filter_map(|drive| {
                        drive.temperature_c.filter(|_| {
                            drive
                                .temperature_sampled_at_ms
                                .is_some_and(|sampled| now_ms().saturating_sub(sampled) <= 10_000)
                        })
                    })
                    .reduce(f64::max)
            });
        thermal_nvme.set_text(
            &storage_temp
                .map(|value| format!("Storage  {value:.0}°C"))
                .unwrap_or_else(|| "Storage  —".into()),
        );

        system_health_panel.set_visible(settings.dashboard.show_system_health);
        cooling_snapshot_panel.set_visible(settings.dashboard.show_cooling_snapshot);
        dash_root.set_spacing(if settings.dashboard.compact { 12 } else { 20 });
        dash_root.set_margin_top(if settings.dashboard.compact { 12 } else { 20 });
        dash_root.set_margin_bottom(if settings.dashboard.compact { 18 } else { 28 });
        settings_health_switch.set_active(settings.dashboard.show_system_health);
        settings_nvme_switch.set_active(settings.dashboard.show_nvme);
        settings_cooling_switch.set_active(settings.dashboard.show_cooling_snapshot);
        settings_compact_switch.set_active(settings.dashboard.compact);
        close_behavior_combo.set_active_id(Some(settings.ui.close_behavior.id()));
        launch_on_login_switch.set_active(settings.ui.launch_on_login);
        start_minimized_switch.set_active(settings.ui.start_minimized_to_tray);
        thermal_notifications_syncing.set(true);
        thermal_notifications_enabled.set_active(settings.thermal_notifications.enabled);
        cpu_thermal_notification_enabled.set_active(
            settings
                .thermal_notifications
                .cpu_temperature_threshold_c
                .is_some(),
        );
        cpu_thermal_notification_threshold.set_value(f64::from(
            settings
                .thermal_notifications
                .cpu_temperature_threshold_c
                .unwrap_or(90),
        ));
        cpu_thermal_notification_threshold
            .set_sensitive(cpu_thermal_notification_enabled.is_active());
        gpu_thermal_notification_enabled.set_active(
            settings
                .thermal_notifications
                .gpu_temperature_threshold_c
                .is_some(),
        );
        gpu_thermal_notification_threshold.set_value(f64::from(
            settings
                .thermal_notifications
                .gpu_temperature_threshold_c
                .unwrap_or(90),
        ));
        gpu_thermal_notification_threshold
            .set_sensitive(gpu_thermal_notification_enabled.is_active());
        thermal_sensor_notifications.set_active(settings.thermal_notifications.sensor_availability);
        thermal_trend_notifications.set_active(settings.thermal_notifications.temperature_trends);
        thermal_recovery_notifications
            .set_active(settings.thermal_notifications.recovery_notifications);
        thermal_notifications_syncing.set(false);
        display_backend.set_text(&format!(
            "{} ({})",
            display_snapshot.backend, display_snapshot.session_type
        ));
        let panel_summary = match (
            display_snapshot.internal_output.as_deref(),
            display_snapshot.current_mode.as_deref(),
            display_snapshot.current_rate,
        ) {
            (Some(output), Some(mode), Some(rate)) => format!("{output} · {mode} · {rate:.2} Hz"),
            (Some(output), Some(mode), _) => {
                format!("{output} · {mode} · current rate unavailable")
            }
            (Some(output), None, _) => format!("{output} · current mode unavailable"),
            _ => "Unavailable".into(),
        };
        display_panel.set_text(&panel_summary);
        display_syncing.set(true);
        display_rate_combo.remove_all();
        for rate in &display_snapshot.supported_rates {
            let rate_id = format!("{rate:.2}");
            display_rate_combo.append(Some(&rate_id), &format!("{rate:.2} Hz"));
        }
        let selected_display_rate = display_draft_rate.or(display_snapshot.current_rate);
        let selected_display_rate_id = selected_display_rate.map(|rate| format!("{rate:.2}"));
        display_rate_combo.set_active_id(selected_display_rate_id.as_deref());
        display_syncing.set(false);
        display_rate_combo
            .set_sensitive(display_snapshot.supported() && !display_action_in_progress);
        display_refresh_button.set_sensitive(!display_action_in_progress);
        display_apply_button.set_sensitive(
            display_snapshot.supported()
                && !display_action_in_progress
                && display_draft_rate.is_some_and(|rate| {
                    display_snapshot
                        .current_rate
                        .is_some_and(|current| (current - rate).abs() >= 0.01)
                }),
        );
        display_apply_button.set_label(if display_action_in_progress {
            "Applying…"
        } else {
            "Apply"
        });
        display_diagnostics.set_text(&display_snapshot.reason);
        remember_charge_switch.set_active(settings.controls.preferred_charge_limit.is_some());
        preferred_charge_spin.set_sensitive(settings.controls.preferred_charge_limit.is_some());
        if let Some(limit) = settings.controls.preferred_charge_limit {
            if preferred_charge_spin.value().round() as u8 != limit {
                preferred_charge_spin.set_value(limit as f64);
            }
        }
        preferred_profile_combo.set_active_id(Some(
            settings
                .controls
                .last_manual_profile
                .as_deref()
                .unwrap_or("none"),
        ));
        automation_enabled.set_active(settings.automation.enabled);
        automation_threshold
            .set_value(settings.automation.battery_threshold_percent.unwrap_or(0) as f64);
        automation_return_threshold.set_value(
            settings
                .automation
                .battery_return_threshold_percent
                .unwrap_or(0) as f64,
        );
        automation_syncing.set(true);
        for (index, (selector, selected)) in [
            (
                &automation_ac_profile,
                settings.automation.ac_profile_id.as_deref(),
            ),
            (
                &automation_battery_profile,
                settings.automation.battery_profile_id.as_deref(),
            ),
            (
                &automation_recovery_profile,
                settings.automation.battery_recovery_profile_id.as_deref(),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut items = vec![(Some("none".into()), "Choose a preset…".into())];
            items.extend(
                settings
                    .profiles
                    .iter()
                    .map(|profile| (Some(profile.id.clone()), profile.name.clone())),
            );
            let active = selected
                .and_then(|id| {
                    settings
                        .profiles
                        .iter()
                        .position(|profile| profile.id == id)
                })
                .map(|index| Some(index as u32 + 1))
                .unwrap_or(Some(0));
            sync_combo_box_text_items(
                selector,
                &mut rendered_automation_profiles[index],
                &items,
                active,
            );
        }
        automation_syncing.set(false);
        let last_transition = automation_status
            .last_transition_ms
            .map(|timestamp| format_timestamp_local(timestamp as i64))
            .unwrap_or_else(|| "none yet".into());
        let power_source = match telemetry.as_ref().and_then(|sample| sample.power_source) {
            Some(PowerSource::Ac) => "AC",
            Some(PowerSource::Battery) => "Battery",
            None => "Unknown",
        };
        let battery_zone = match telemetry.as_ref().and_then(|sample| sample.battery_percent) {
            Some(percent) if power_source == "Battery" => {
                match settings.automation.battery_threshold_percent {
                    Some(lower) if percent <= f32::from(lower) => "lower threshold reached",
                    Some(_)
                        if settings
                            .automation
                            .battery_return_threshold_percent
                            .is_some_and(|upper| percent >= f32::from(upper)) =>
                    {
                        "recovery threshold reached"
                    }
                    Some(_) => "between thresholds",
                    None => "legacy Battery rule",
                }
            }
            Some(_) if power_source == "AC" => "AC source",
            _ => "unknown",
        };
        let last_profile = automation_status
            .last_profile_id
            .as_deref()
            .map(|id| {
                settings
                    .profiles
                    .iter()
                    .find(|profile| profile.id == id)
                    .map(|profile| profile.name.as_str())
                    .unwrap_or(id)
            })
            .unwrap_or("none yet");
        let pending_profile = automation_status
            .pending_profile_id
            .as_deref()
            .map(|id| {
                settings
                    .profiles
                    .iter()
                    .find(|profile| profile.id == id)
                    .map(|profile| profile.name.as_str())
                    .unwrap_or(id)
            })
            .unwrap_or("none");
        automation_state_label.set_text(&format!(
            "State: {} · Power: {power_source} · Battery zone: {battery_zone} · Source sample: {} · Last transition: {last_transition} · Last confirmed: {last_profile} · Pending: {pending_profile}",
            automation_status.state,
            automation_status.source_freshness,
        ));
        automation_explanation_label.set_text(&automation_status.explanation);
        let component_results = if automation_status.component_results.is_empty() {
            "none".to_string()
        } else {
            automation_status.component_results.join("; ")
        };
        automation_result_label.set_text(&format!(
            "{} · Retries: {} · Components: {}",
            automation_status.last_result, automation_status.retry_status, component_results
        ));
        automation_resume.set_sensitive(automation_can_resume(&automation_status.state));
        let mut profile_items = vec![(None, "New profile".into())];
        profile_items.extend(
            settings
                .profiles
                .iter()
                .map(|profile| (Some(profile.id.clone()), profile.name.clone())),
        );
        let profile_active = selected_saved_profile_id
            .as_ref()
            .and_then(|id| {
                settings
                    .profiles
                    .iter()
                    .position(|profile| &profile.id == id)
            })
            .map(|index| Some(index as u32 + 1))
            .unwrap_or(Some(0));
        saved_profile_syncing.set(true);
        sync_combo_box_text_items(
            &saved_profile_select,
            &mut rendered_saved_profiles,
            &profile_items,
            profile_active,
        );
        sync_saved_profile_editor_widgets(
            &saved_profile_syncing,
            &saved_profile_name,
            &saved_profile_platform,
            &saved_profile_charge_enabled,
            &saved_profile_charge_limit,
            saved_profile_draft
                .as_ref()
                .map(|profile| (profile, saved_profile_charge_limit_value)),
            &saved_profile_creation_draft,
        );
        if let Some(draft) = saved_profile_draft.as_ref() {
            let mut details = Vec::new();
            for (role, control) in &draft.settings.fan_controls {
                let label = match role {
                    rog_core::ProfileFanRole::Cpu => "CPU",
                    rog_core::ProfileFanRole::Gpu => "GPU",
                    rog_core::ProfileFanRole::Mid => "Mid",
                };
                match control {
                    rog_core::ProfileFanControl::Auto => details.push(format!(
                        "{label}: saved Auto preference{}",
                        if profile_fan_role_available(&fan_state.fans, *role, false) {
                            " (currently mapped)"
                        } else {
                            " (not mapped on this device)"
                        }
                    )),
                    rog_core::ProfileFanControl::Curve(curve) => details.push(format!(
                        "{label}: saved {}-point curve ({:?}); {}",
                        curve.points.len(),
                        curve.provenance,
                        if profile_fan_role_available(&fan_state.fans, *role, true) {
                            "current curve capability is reported; it will still be revalidated before application"
                        } else {
                            "not mapped to a verified curve channel on this device"
                        }
                    )),
                }
            }
            if let Some(saved_lighting) = draft.settings.lighting.as_ref() {
                let supported = lighting.as_ref().is_some_and(|live| {
                    live.supports_modes
                        && live.supported_modes.iter().any(|mode| {
                            rog_core::LightingMode::from_backend_label(mode).same_user_mode(
                                &rog_core::LightingMode::from_backend_label(&saved_lighting.effect),
                            )
                        })
                });
                details.push(format!(
                    "Lighting effect {} on this device",
                    if supported {
                        "is currently available"
                    } else {
                        "is unavailable"
                    }
                ));
                if !supported {
                    details.push(format!(
                        "{} is retained in this preset and was not substituted",
                        saved_lighting.effect
                    ));
                }
            }
            if let Some(mode) = draft.settings.gpu_mode.as_ref() {
                details.push(format!("Saved GPU mode preference: {mode:?}"));
            }
            let profile_summary = if details.is_empty() {
                "This preset currently contains no desired hardware settings. It remains separate from live device state.".to_string()
            } else {
                format!(
                    "{} Saved values are desired settings only; live hardware is not changed.",
                    details.join(" · ")
                )
            };
            saved_profile_summary.set_text(&profile_summary);
        } else {
            saved_profile_summary.set_text(
                "No profile selected. Create a preset with a name; nothing is applied to hardware.",
            );
        }
        saved_profile_syncing.set(false);
        let selected_profile = selected_saved_profile_id.is_some();
        let profile_schema_supported = saved_profile_draft
            .as_ref()
            .is_none_or(|draft| draft.schema_version <= rog_core::PROFILE_SCHEMA_VERSION);
        if !profile_schema_supported {
            saved_profile_summary.set_text(&format!(
                "This profile uses schema version {} from a newer application. It is retained read-only.",
                saved_profile_draft.as_ref().map(|draft| draft.schema_version).unwrap_or_default()
            ));
        }
        let profile_draft_is_dirty = saved_profile_draft.as_ref().is_some_and(|draft| {
            settings
                .profiles
                .iter()
                .find(|profile| profile.id == draft.id)
                .is_some_and(|saved| saved != draft)
        });
        saved_profile_create.set_sensitive(!saved_profile_action_in_progress);
        saved_profile_duplicate.set_sensitive(
            selected_profile && profile_schema_supported && !saved_profile_action_in_progress,
        );
        saved_profile_save.set_sensitive(
            selected_profile
                && profile_schema_supported
                && profile_draft_is_dirty
                && !saved_profile_action_in_progress,
        );
        saved_profile_delete.set_sensitive(selected_profile && !saved_profile_action_in_progress);
        saved_profile_select.set_sensitive(!saved_profile_action_in_progress);
        saved_profile_name
            .set_sensitive(!saved_profile_action_in_progress && profile_schema_supported);
        saved_profile_platform
            .set_sensitive(!saved_profile_action_in_progress && profile_schema_supported);
        saved_profile_charge_enabled
            .set_sensitive(!saved_profile_action_in_progress && profile_schema_supported);
        saved_profile_charge_limit.set_sensitive(
            !saved_profile_action_in_progress
                && profile_schema_supported
                && saved_profile_charge_enabled.is_active(),
        );
        cpu_usage_graph.set_samples(&cpu_usage_history);
        cpu_temp_graph.set_samples(&cpu_temp_history);
        dashboard_cpu_sparkline.set_samples(&cpu_usage_history);
        live_cpu_usage_sparkline.set_samples(&cpu_usage_history);
        live_cpu_temp_sparkline.set_samples(&cpu_temp_history);
        live_gpu_temp_sparkline.set_samples(&gpu_temp_history);
        gpu_temp_graph.set_samples(&gpu_temp_history);
        gpu_usage_graph.set_samples(&gpu_usage_history);
        gpu_history_group.set_visible(gpu_history_has_finite_samples(
            &gpu_temp_history,
            &gpu_usage_history,
        ));
        live_memory_sparkline.set_samples(&memory_usage_history);
        live_gpu_usage_sparkline.set_samples(&gpu_usage_history);

        connection_status.remove_css_class("connected");
        connection_status.remove_css_class("disconnected");
        let state_received = telemetry.is_some();

        let install_health = installation_health(&daemon_identity, privileged_status.as_ref());
        match install_health {
            InstallationHealth::Checking => {
                setup_installation_value.set_text("Checking");
                setup_installation_row.set_subtitle(
                    "Reading the session and privileged service identities without requesting authorization.",
                );
            }
            InstallationHealth::Ready => {
                setup_installation_value.set_text("Ready");
                setup_installation_row.set_subtitle(
                    "The session daemon, system D-Bus helper, and PolicyKit integration match this application release.",
                );
            }
            InstallationHealth::StaleDaemon => {
                setup_installation_value.set_text("Service restart needed");
                setup_installation_row.set_subtitle(
                    "ROG Helper was updated, but this user session is still connected to an older service process.",
                );
            }
            InstallationHealth::NeedsAttention => {
                setup_installation_value.set_text("Needs attention");
                setup_installation_row.set_subtitle(
                    "One or more required package integrations are unavailable. Optional providers do not affect this result.",
                );
            }
        }

        update_setup_dependency_row(
            &setup_status,
            DependencyKind::RogHelperd,
            &setup_daemon_row,
            &setup_daemon_value,
        );
        update_setup_dependency_row(
            &setup_status,
            DependencyKind::Asusd,
            &setup_asusd_row,
            &setup_asusd_value,
        );
        update_setup_dependency_row(
            &setup_status,
            DependencyKind::Supergfxd,
            &setup_supergfxd_row,
            &setup_supergfxd_value,
        );
        update_setup_dependency_row(
            &setup_status,
            DependencyKind::UPower,
            &setup_upower_row,
            &setup_upower_value,
        );
        update_setup_dependency_row(
            &setup_status,
            DependencyKind::NvidiaSmi,
            &setup_nvidia_row,
            &setup_nvidia_value,
        );
        update_setup_permission_row(
            &setup_status,
            PermissionKind::CpuPolicyWrites,
            &setup_cpu_row,
            &setup_cpu_value,
        );
        update_setup_permission_row(
            &setup_status,
            PermissionKind::KeyboardLightingWrites,
            &setup_lighting_row,
            &setup_lighting_value,
        );
        let lighting_access =
            lighting_privileged_access_state(privileged_status.as_ref(), lighting.as_ref(), &caps);
        setup_lighting_value.set_text(match lighting_access {
            AccessUiState::Available => "Writable",
            AccessUiState::AvailableWithAdministrator => "Authentication on Apply",
            AccessUiState::Authorized => "Authorized",
            AccessUiState::NotRequired => "Not required",
            _ => lighting_access.label(),
        });
        set_setup_value_status(&setup_lighting_value, lighting_access.css_class());
        setup_lighting_row.set_subtitle(match lighting_access {
            AccessUiState::AvailableWithAdministrator => {
                "The selected keyboard-brightness path requests PolicyKit authorization only when Apply is pressed."
            }
            AccessUiState::Authorized => {
                "Keyboard brightness was authorized for this session."
            }
            AccessUiState::AuthorizationDenied => {
                "Administrator authorization was denied. Apply again to retry."
            }
            AccessUiState::ReadOnly => {
                "Keyboard brightness is readable, but the selected path has no available write permission."
            }
            AccessUiState::UnsupportedHardware => {
                "No supported keyboard-brightness interface was detected."
            }
            AccessUiState::Unavailable => "The keyboard-brightness write path is unavailable.",
            AccessUiState::Checking => "Checking keyboard-brightness write readiness.",
            _ => "The selected keyboard-brightness backend accepts writes for this user.",
        });
        update_setup_permission_row(
            &setup_status,
            PermissionKind::FanControls,
            &setup_fans_row,
            &setup_fans_value,
        );
        update_administrator_access_rows(
            privileged_status.as_ref(),
            &cpu_caps,
            &fan_state,
            lighting.as_ref(),
            &caps,
            &administrator_access_rows,
        );
        if daemon_identity.compatible {
            setup_daemon_value.set_text("Connected");
            setup_daemon_row.set_subtitle(&format!(
                "Session API v{} · service {} build {} · UI {} build {}",
                daemon_identity.api_version.unwrap_or_default(),
                daemon_identity
                    .package_version
                    .as_deref()
                    .unwrap_or("unknown"),
                daemon_identity.build_id.as_deref().unwrap_or("unknown"),
                env!("CARGO_PKG_VERSION"),
                env!("ROG_HELPER_BUILD_ID")
            ));
        } else if daemon_identity.is_stale() {
            setup_daemon_value.set_text("Restart needed");
            setup_daemon_row.set_subtitle(&daemon_identity.detail);
        } else if !daemon_identity.connected {
            setup_daemon_value.set_text("Unavailable");
            setup_daemon_row.set_subtitle(&daemon_identity.detail);
        }
        restart_daemon_button.set_visible(daemon_identity.is_stale());
        restart_daemon_button
            .set_sensitive(daemon_identity.is_stale() && !daemon_restart_in_progress);
        restart_daemon_button.set_label(if daemon_restart_in_progress {
            "Restarting…"
        } else {
            "Restart Service"
        });
        refresh_setup_button.set_sensitive(!setup_refreshing);
        refresh_setup_button.set_label(if setup_refreshing {
            "Rechecking…"
        } else {
            "Recheck Installation"
        });
        guided_setup.update(
            &setup_status,
            privileged_status.as_ref(),
            &setup_assistant_report,
            setup_refreshing,
        );
        setup_advanced_buffer.set_text(&setup_status.to_report_text(true));
        if setup_status.issues.is_empty() {
            setup_issues_row.set_title("No setup issues detected");
            setup_issues_row
                .set_subtitle("All relevant live service and permission checks currently pass.");
        } else {
            setup_issues_row
                .set_title(&format!("{} items need review", setup_status.issue_count()));
            setup_issues_row.set_subtitle(
                &setup_status
                    .issues
                    .iter()
                    .map(|issue| format!("{} — {}", issue.title, issue.guidance))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        update_setup_feature_row(
            &setup_profiles_row,
            &setup_profiles_value,
            &caps.profile_access,
        );
        update_setup_feature_row(
            &setup_charge_row,
            &setup_charge_value,
            &caps.charge_limit_access,
        );
        update_setup_feature_row(&setup_gpu_row, &setup_gpu_value, &caps.gpu_mode_access);
        update_setup_feature_row(
            &setup_kbd_support_row,
            &setup_kbd_support_value,
            &caps.kbd_backlight_access,
        );
        if let Some(lighting) = lighting.as_ref() {
            let rgb_hardware_supported = lighting_rgb_hardware_supported(lighting);
            setup_rgb_support_value.set_text(if rgb_hardware_supported {
                if native_rgb_validation_required(lighting) {
                    "Detected · writes blocked pending physical validation"
                } else {
                    "Available"
                }
            } else {
                "Unsupported"
            });
            setup_rgb_support_row.set_subtitle(if native_rgb_validation_required(lighting) {
                "Verified native Aura RGB hardware is detected; writes remain blocked pending exact-hardware physical validation."
            } else if rgb_hardware_supported {
                "The selected backend reports single-target RGB hardware support."
            } else {
                "The selected backend does not report RGB hardware support."
            });
            setup_aura_hid_value.set_text(if lighting.backend_kind == "native-aura-hid" {
                "Detected"
            } else if lighting.supports_rgb {
                "Not selected"
            } else {
                "Not detected"
            });
            setup_aura_hid_row.set_subtitle(if lighting.backend_kind == "native-aura-hid" {
                "The exact allow-listed ASUS Aura HID identity is the active RGB backend."
            } else {
                "Native Aura HID is shown only when the complete verified identity matches."
            });
            let lighting_service_ready = lighting.privileged_helper_installed
                && lighting.privileged_helper_reachable
                && lighting.privileged_helper_compatible
                && lighting.polkit_available
                && lighting.privileged_lighting_category_available;
            setup_lighting_service_value.set_text(if lighting_service_ready {
                "Ready"
            } else if !lighting.privileged_helper_installed {
                "Missing"
            } else if !lighting.privileged_helper_compatible {
                "Incompatible"
            } else {
                "Unavailable"
            });
            setup_lighting_service_row.set_subtitle(&lighting_readiness_message(lighting));
            setup_rgb_writes_value.set_text(if native_rgb_validation_required(lighting) {
                "Physical validation required"
            } else if !rgb_hardware_supported {
                "Unsupported"
            } else if lighting.supports_rgb && lighting.can_set {
                if lighting.authorization_required {
                    "Authentication required on Apply"
                } else {
                    "Available"
                }
            } else {
                "Unavailable"
            });
            setup_rgb_writes_row.set_subtitle(if native_rgb_validation_required(lighting) {
                "The detected native Aura RGB path remains blocked until this exact hardware has approved physical validation."
            } else if lighting.authorization_required && lighting.can_set
            {
                "Editing is available now; PolicyKit authorizes only the submitted Apply operation."
            } else if lighting.can_set {
                "The selected lighting backend has a ready write path."
            } else {
                "See the privileged lighting service status for the unavailable write path."
            });
        } else {
            for value in [
                &setup_rgb_support_value,
                &setup_aura_hid_value,
                &setup_lighting_service_value,
                &setup_rgb_writes_value,
            ] {
                value.set_text("Unavailable");
            }
            setup_rgb_support_row.set_subtitle("No lighting backend state was received.");
            setup_aura_hid_row.set_subtitle("No verified native Aura backend was reported.");
            setup_lighting_service_row
                .set_subtitle("Refresh Setup & Access after rog-helperd reconnects.");
            setup_rgb_writes_row.set_subtitle("No RGB write path is currently available.");
        }
        setup_fan_support_value.set_text(if fan_state.caps.has_individual_fan_control {
            "Available"
        } else if !fan_state.fans.is_empty() {
            "Telemetry only"
        } else {
            "Unsupported"
        });
        setup_fan_support_row.set_subtitle(if fan_state.caps.has_individual_fan_control {
            "Fan telemetry and at least one writable manual-control endpoint are available."
        } else if !fan_state.fans.is_empty() {
            "Fan RPM is available, but no writable manual-control endpoint was confirmed."
        } else {
            "No supported fan telemetry or control endpoint was detected."
        });
        if daemon_error.is_some() {
            connection_status.set_text("Daemon offline");
            connection_status.add_css_class("disconnected");
            diag_daemon_card.set_value("Offline");
            diag_daemon_card.set_status_chip(Some("Error"));
            diag_daemon_card.set_subtitle(Some(DAEMON_DBUS_NAME));
        } else if !state_received {
            connection_status.set_text("Connecting…");
            diag_daemon_card.set_value("Connecting");
            diag_daemon_card.set_status_chip(Some("Pending"));
            diag_daemon_card.set_subtitle(Some(DAEMON_DBUS_NAME));
        } else {
            connection_status.set_text("System connected");
            connection_status.add_css_class("connected");
            diag_daemon_card.set_value("Connected");
            diag_daemon_card.set_status_chip(Some("Available"));
            diag_daemon_card.set_subtitle(Some(DAEMON_DBUS_NAME));
        }
        let available_controls = [
            caps.profile_access.is_available(),
            caps.gpu_mode_access.is_available(),
            caps.charge_limit_access.is_available(),
            caps.kbd_backlight_access.is_available(),
            fan_state.caps.has_individual_fan_control,
        ]
        .into_iter()
        .filter(|available| *available)
        .count()
            + cpu_caps
                .control_access
                .iter()
                .filter(|control| control.status.is_writable())
                .count();
        if daemon_error.is_some() {
            system_card.set_status_chip(Some("Daemon disconnected"));
            set_dashboard_status(
                &health_daemon_indicator,
                &health_daemon,
                "Disconnected",
                "status-error",
            );
        } else if state_received {
            system_card.set_status_chip(Some("Daemon connected"));
            set_dashboard_status(
                &health_daemon_indicator,
                &health_daemon,
                "Connected",
                "status-ok",
            );
        } else {
            system_card.set_status_chip(Some("Connecting"));
            set_dashboard_status(
                &health_daemon_indicator,
                &health_daemon,
                "Connecting",
                "status-info",
            );
        }

        let asusd_available = caps.profile_access.is_available();
        let asusd_missing = caps.profile_access.status == FeatureAccessState::MissingBackend;
        if asusd_available {
            set_dashboard_status(
                &health_asusd_indicator,
                &health_asusd,
                "Available",
                "status-ok",
            );
        } else if asusd_missing {
            set_dashboard_status(
                &health_asusd_indicator,
                &health_asusd,
                "Missing",
                "status-warning",
            );
        } else {
            set_dashboard_status(
                &health_asusd_indicator,
                &health_asusd,
                "Unavailable",
                "status-info",
            );
        }
        if caps.gpu_mode_access.is_available() {
            set_dashboard_status(
                &health_supergfxd_indicator,
                &health_supergfxd,
                "Available",
                "status-ok",
            );
        } else if caps.gpu_mode_access.status == FeatureAccessState::MissingBackend {
            set_dashboard_status(
                &health_supergfxd_indicator,
                &health_supergfxd,
                "Missing",
                "status-warning",
            );
        } else {
            set_dashboard_status(
                &health_supergfxd_indicator,
                &health_supergfxd,
                "Unavailable",
                "status-info",
            );
        }

        let writable_cpu_controls = cpu_caps
            .control_access
            .iter()
            .filter(|control| control.status.is_writable())
            .count();
        let cpu_auth_required = cpu_caps.control_access.iter().any(|control| {
            matches!(
                control.status,
                CpuAccessState::AuthorizationRequired | CpuAccessState::AuthorizationDenied
            )
        });
        if writable_cpu_controls > 0 {
            set_dashboard_status(
                &health_cpu_indicator,
                &health_cpu,
                &format!("{writable_cpu_controls} writable"),
                "status-ok",
            );
        } else {
            set_dashboard_status(
                &health_cpu_indicator,
                &health_cpu,
                if cpu_auth_required {
                    "Authentication on Apply"
                } else {
                    "Read-only"
                },
                if cpu_auth_required {
                    "status-warning"
                } else {
                    "status-info"
                },
            );
        }
        set_dashboard_status(
            &health_lighting_indicator,
            &health_lighting,
            lighting_access.label(),
            lighting_access.css_class(),
        );
        if fan_state.caps.has_individual_fan_control {
            set_dashboard_status(
                &health_fans_indicator,
                &health_fans,
                "Available",
                "status-ok",
            );
        } else if !fan_state.fans.is_empty() {
            set_dashboard_status(
                &health_fans_indicator,
                &health_fans,
                "Telemetry only",
                "status-info",
            );
        } else {
            set_dashboard_status(
                &health_fans_indicator,
                &health_fans,
                "Unavailable",
                "status-info",
            );
        }
        diag_capabilities_card.set_value(available_controls.to_string());
        diag_capabilities_card.set_subtitle(Some("Capability-gated control groups"));
        diag_warnings_card.set_value(warnings.len().to_string());
        diag_warnings_card.set_subtitle(Some(if warnings.is_empty() {
            "No daemon warnings reported"
        } else {
            "Review the report below"
        }));
        diag_warnings_card.set_status_chip(Some(if warnings.is_empty() {
            "Normal"
        } else {
            "Attention"
        }));
        diag_service_daemon.set_text(if daemon_error.is_some() {
            "Unavailable"
        } else if state_received {
            "Connected"
        } else {
            "Connecting"
        });
        diag_service_asusd.set_text(&feature_value_label(&caps.profile_access));
        diag_service_supergfxd.set_text(&feature_value_label(&caps.gpu_mode_access));
        diag_capability_profiles.set_text(&feature_value_label(&caps.profile_access));
        diag_capability_gpu.set_text(&feature_value_label(&caps.gpu_mode_access));
        diag_capability_charge.set_text(&feature_value_label(&caps.charge_limit_access));
        diag_capability_lighting.set_text(&feature_value_label(&caps.kbd_backlight_access));
        let cpu_permission_text = if writable_cpu_controls > 0 {
            format!("{writable_cpu_controls} directly writable controls")
        } else if cpu_auth_required {
            "Authentication on Apply".to_string()
        } else {
            "Read-only".to_string()
        };
        diag_permission_cpu.set_text(&cpu_permission_text);
        diag_permission_lighting.set_text(lighting_access.label());
        diag_permission_fans.set_text(if fan_state.caps.has_individual_fan_control {
            "Available"
        } else {
            "Read-only"
        });
        diag_warning_summary.set_text(if warnings.is_empty() {
            "No active warnings"
        } else if warnings.len() == 1 {
            &warnings[0]
        } else {
            "Multiple warnings · expand the raw report for details"
        });

        fan_backend_label.set_text(&format!("backend: {}", fan_state.caps.fan_backend));
        update_backend_pill_class(&fan_backend_label, &fan_state.caps.fan_backend);
        let fan_word = if fan_state.caps.fan_count == 1 {
            "RPM endpoint"
        } else {
            "RPM endpoints"
        };
        let mapped_asus_channels = fan_state
            .fans
            .iter()
            .filter(|fan| fan.pwm_endpoint_verified && fan.id.starts_with("asus-wmi:"))
            .count();
        fan_count_label.set_text(&format!(
            "{mapped_asus_channels} mapped ASUS channels · {} {fan_word}",
            fan_state.caps.fan_count
        ));
        fan_mode_label.set_text(fan_mode_label_text(fan_state.mode));
        mode_profile.set_text(profile.as_deref().unwrap_or("—"));
        mode_gpu.set_text(gpu_mode.as_deref().unwrap_or("—"));
        mode_cooling.set_text(match fan_state.mode {
            FanControlMode::Auto => "BIOS Auto",
            FanControlMode::Unsupported => "—",
            mode => fan_mode_label_text(mode),
        });
        fan_mapping_label.set_text(&fan_mapping_status(
            mapped_asus_channels,
            fan_state.fans.iter().any(|fan| !fan.pwm_endpoint_verified),
        ));
        fan_mapping_label.set_visible(!fan_state.fans.is_empty());
        fan_last_action_label.set_text(
            fan_state
                .last_action
                .as_deref()
                .unwrap_or("No fan action applied in this session."),
        );
        fan_sync_switch.set_sensitive(fan_state.caps.has_fan_sync_control);
        let fan_sync_enabled = fan_sync_edit.draft.unwrap_or(fan_state.sync_enabled);
        if fan_sync_switch.is_active() != fan_sync_enabled {
            fan_sync_switch.set_active(fan_sync_enabled);
        }
        let manual_available = fan_state.caps.has_fan_manual_percent;
        let selected_id = curve_target_fan
            .borrow()
            .clone()
            .filter(|selected| fan_curve_tab_available(&fan_state.fans, selected))
            .or_else(|| {
                ["asus-wmi:cpu", "asus-wmi:gpu", "asus-wmi:mid"]
                    .into_iter()
                    .find(|id| fan_curve_tab_available(&fan_state.fans, id))
                    .map(str::to_string)
            });
        for (tab, id) in [
            (&curve_cpu_tab, "asus-wmi:cpu"),
            (&curve_gpu_tab, "asus-wmi:gpu"),
            (&curve_mid_tab, "asus-wmi:mid"),
        ] {
            let available = fan_curve_tab_available(&fan_state.fans, id);
            tab.set_visible(available);
            if available && selected_id.as_deref() == Some(id) && !tab.is_active() {
                tab.set_active(true);
            }
        }
        let selected_fan = selected_id.as_deref().and_then(|id| {
            fan_state.fans.iter().find(|fan| {
                fan.id == id && (fan.fan_write_policy.abi_detected || fan.curve_readback.is_some())
            })
        });
        fan_guardian_label.set_text(&fan_guardian_summary(&fan_state, selected_fan));
        let selected_writable = selected_fan.is_some_and(fan_curve_apply_authorized);
        let selected_editable = selected_fan.is_some_and(fan_curve_draft_editable);
        let curve_apply_in_progress = curve_apply_pending.borrow().is_some();
        let fan_authorization_required =
            selected_fan.is_some_and(|fan| fan.access_state == "authorization_required");
        let manual_authorization_required = fan_state
            .fans
            .iter()
            .any(|fan| fan.access_state == "authorization_required");
        curve_writable.set(selected_writable);
        fan_manual_scale.set_sensitive(manual_available);
        fan_manual_apply.set_sensitive(manual_available);
        fan_manual_apply.set_label(if manual_authorization_required {
            "Unlock & Apply"
        } else {
            "Apply"
        });
        fan_boost_5.set_sensitive(fan_state.caps.has_fan_boost);
        fan_boost_10.set_sensitive(fan_state.caps.has_fan_boost);
        fan_boost_15.set_sensitive(fan_state.caps.has_fan_boost);
        let boost_recovery_available = fan_boost_recovery_available(&fan_state);
        fan_stop_boost.set_sensitive(boost_recovery_available);
        fan_stop_boost.set_visible(boost_recovery_available);
        let emergency_recovery_available =
            fan_auto_action_available(&fan_state.fans, None, fan_state.guardian_status.as_ref());
        fan_auto_button.set_sensitive(emergency_recovery_available);
        fan_auto_button.set_visible(emergency_recovery_available);
        fan_auto_status_label.set_visible(!emergency_recovery_available);
        fan_auto_status_label.set_text(fan_auto_status_text(&fan_state));
        fan_mode_combo.set_sensitive(
            fan_state.caps.has_fan_manual_percent
                || fan_state.caps.fan_curve_writable
                || fan_state.caps.has_fan_boost,
        );
        controls_hint.set_text(&fan_controls_hint(&fan_state));
        curve_preview.set_enabled(selected_editable && !curve_apply_in_progress);
        for input in curve_temp_inputs.iter().chain(curve_duty_inputs.iter()) {
            input.set_sensitive(selected_editable && !curve_apply_in_progress);
        }
        for button in [&curve_quiet, &curve_balanced, &curve_performance] {
            button.set_sensitive(selected_editable && !curve_apply_in_progress);
        }
        curve_import.set_sensitive(selected_fan.is_some_and(fan_curve_import_available));
        let curve_recovery_available = !curve_apply_in_progress
            && selected_fan.is_some_and(fan_auto_recovery_available)
            && fan_auto_action_available(
                &fan_state.fans,
                selected_id.as_deref(),
                fan_state.guardian_status.as_ref(),
            );
        curve_auto.set_sensitive(curve_recovery_available);
        curve_auto.set_visible(curve_recovery_available);
        curve_auto.set_label("Emergency recovery");
        curve_auto.set_tooltip_text(Some(
            "Available only while the Guardian reports an armed recovery marker.",
        ));
        curve_apply.set_sensitive(fan_curve_apply_enabled(
            selected_writable && !curve_apply_in_progress,
            curve_dirty.get(),
            curve_valid.get(),
        ));
        curve_apply.set_label(if fan_authorization_required {
            "Unlock & Apply curve"
        } else {
            "Apply curve"
        });
        curve_reset.set_sensitive(selected_editable && !curve_apply_in_progress);
        curve_status.set_text(&fan_curve_access_label(selected_fan));
        if let Some(fan) = selected_fan {
            let rpm = fan
                .current_rpm
                .map(|value| format!("{value} RPM"))
                .unwrap_or_else(|| "RPM unavailable".to_string());
            let package_temp = telemetry.as_ref().and_then(|t| match fan.id.as_str() {
                "asus-wmi:cpu" => t
                    .cpu_temp_c
                    .map(|value| format!("CPU package sensor {value:.0}°C")),
                "asus-wmi:gpu" => t
                    .gpu_temp_c
                    .map(|value| format!("GPU system sensor {value:.0}°C")),
                _ => None,
            });
            let temp_text =
                package_temp.unwrap_or_else(|| "temperature sensor unavailable".to_string());
            curve_context.set_text(&format!(
                "{} · {rpm} · {temp_text}. This is system telemetry, not a fan-mounted sensor.",
                fan.label
            ));
            curve_preview.set_current_temp(telemetry.as_ref().and_then(
                |t| match fan.id.as_str() {
                    "asus-wmi:cpu" => t.cpu_temp_c,
                    "asus-wmi:gpu" => t.gpu_temp_c,
                    _ => None,
                },
            ));
        } else {
            curve_context.set_text("No verified semantic curve channel is currently mapped.");
            curve_preview.set_current_temp(None);
        }
        if let Some((pending_id, requested)) = curve_apply_pending.borrow().clone() {
            let action_confirmed = shared_clone
                .lock()
                .ok()
                .and_then(|state| state.fan_curve_apply_confirmed.clone())
                .as_ref()
                == Some(&(pending_id.clone(), requested.clone()));
            if let Some(error) = action_error_txt.as_deref() {
                curve_apply_result.set_text(&format!("Apply failed; draft retained. {error}"));
                *curve_apply_pending.borrow_mut() = None;
            } else if action_confirmed {
                if let Some(readback) = fan_state
                    .fans
                    .iter()
                    .find(|fan| fan.id == pending_id)
                    .and_then(|fan| fan.curve_readback.as_ref())
                {
                    let actual = fan_curve_points_from_readback(readback).unwrap_or_default();
                    if actual == requested {
                        curve_apply_result
                            .set_text("Applied and confirmed by current backend readback.");
                        curve_drafts
                            .borrow_mut()
                            .insert(pending_id.clone(), (actual, false));
                        curve_baselines
                            .borrow_mut()
                            .insert(pending_id.clone(), requested.clone());
                        if curve_target_fan.borrow().as_deref() == Some(pending_id.as_str()) {
                            curve_dirty.set(false);
                        }
                        *curve_apply_pending.borrow_mut() = None;
                    } else {
                        curve_apply_result.set_text("The Apply operation completed, but current readback does not match the requested draft. It is not confirmed; draft retained.");
                        *curve_apply_pending.borrow_mut() = None;
                    }
                } else {
                    curve_apply_result.set_text("Apply operation completed, but readback is unavailable; the requested curve is not confirmed.");
                    *curve_apply_pending.borrow_mut() = None;
                }
            } else {
                curve_apply_result.set_text("Apply submitted; waiting for the daemon operation to finish. The draft is not yet confirmed.");
            }
        } else if action_error_txt.is_some() {
            curve_apply_result.set_text(&format!(
                "Last fan action failed: {}",
                action_error_txt.as_deref().unwrap_or("unknown error")
            ));
        }
        if !curve_dirty.get() {
            curve_validation.set_text(
                "Draft unchanged. Choose a preset, import, or edit a point before Apply.",
            );
        } else if !curve_valid.get() {
            // Keep the validator's specific reason visible.
        } else if !selected_writable {
            curve_validation.set_text(&format!(
                "Draft is local only. {}",
                fan_curve_access_label(selected_fan)
            ));
        } else {
            curve_validation
                .set_text("Draft structure is valid; hardware is unchanged until Apply.");
        }
        fan_sync_row.set_subtitle(&fan_sync_subtitle(&fan_state));
        fan_manual_row.set_subtitle(&fan_manual_subtitle(&fan_state));
        fan_boost_row.set_subtitle(&fan_boost_subtitle(&fan_state));
        fan_mode_row.set_subtitle(fan_mode_label_text(fan_state.mode));
        fans_banner.set_title(&fan_banner_title(&fan_state));
        fans_banner.set_revealed(
            !fan_state.caps.has_individual_fan_control || !fan_state.caps.warnings.is_empty(),
        );
        update_fan_visual_slots(&hero_fan_slots, &fan_state.fans);
        let additional = fan_state
            .fans
            .iter()
            .filter(|fan| !fan.pwm_endpoint_verified)
            .map(|fan| format!("{}: {}", fan.label, fan_rpm_text(fan, now_ms())))
            .collect::<Vec<_>>();
        additional_fan_sensors.set_text(&format!(
            "Additional RPM sensors · physical identity unverified: {}",
            additional.join(" · ")
        ));
        additional_fan_sensors.set_visible(!additional.is_empty());
        update_fan_card_slots(&fan_card_slots, &fan_state.fans);
        update_diagnostics_buffer(
            &fan_cards_buffer,
            &fan_cards_scroll,
            &fan_state_diagnostics_text(&fan_state),
        );

        if let Some(t) = telemetry {
            let mut sensor_rows = thermal_sensor_rows(&t.thermal_sensors, &t.thermal_history);
            for id in &settings.thermal_history.selected_sensor_ids {
                if !t.thermal_sensors.iter().any(|sensor| &sensor.id == id) {
                    sensor_rows.push((
                        id.clone(),
                        "Previously selected temperature sensor".into(),
                        "Unavailable; it will resume tracking if the same sensor ID returns. Turn off to remove this selection.".into(),
                    ));
                }
            }
            let history_stats =
                thermal_history_stats_text(&t.thermal_history, thermal_history_range.get());
            if thermal_history_stats_label.text().as_str() != history_stats {
                thermal_history_stats_label.set_text(&history_stats);
            }
            cooling_cpu_history_graph.set_history_points(&thermal_history_points(
                &t.thermal_history,
                "cpu.package",
                thermal_history_range.get(),
            ));
            cooling_gpu_history_graph.set_history_points(&thermal_history_points(
                &t.thermal_history,
                "gpu.core",
                thermal_history_range.get(),
            ));
            for (graph, id, label) in [
                (
                    &cooling_cpu_fan_history_graph,
                    "fan.rpm.asus-wmi:cpu",
                    "CPU fan RPM",
                ),
                (
                    &cooling_gpu_fan_history_graph,
                    "fan.rpm.asus-wmi:gpu",
                    "GPU fan RPM",
                ),
                (
                    &cooling_mid_fan_history_graph,
                    "fan.rpm.asus-wmi:mid",
                    "Mid fan RPM",
                ),
            ] {
                let history = t
                    .thermal_history
                    .iter()
                    .find(|series| series.sensor_id == id);
                graph.widget().set_visible(history.is_some());
                graph.set_title(if history.is_some() {
                    label
                } else {
                    "Fan RPM unavailable"
                });
                graph.set_history_points(&thermal_history_points(
                    &t.thermal_history,
                    id,
                    thermal_history_range.get(),
                ));
            }
            for (index, graph) in cooling_selected_history_graphs.iter().enumerate() {
                let selected_id = settings.thermal_history.selected_sensor_ids.get(index);
                let sensor = selected_id
                    .and_then(|id| t.thermal_sensors.iter().find(|sensor| &sensor.id == id));
                graph.widget().set_visible(sensor.is_some());
                if let Some(sensor) = sensor {
                    graph.set_title(&format!("{} temperature", sensor.original_label));
                    graph.set_history_points(&thermal_history_points(
                        &t.thermal_history,
                        &sensor.id,
                        thermal_history_range.get(),
                    ));
                } else {
                    graph.set_history_points(&[]);
                }
            }
            let sensor_signature = sensor_rows
                .iter()
                .map(|(id, title, _)| (id.clone(), title.clone()))
                .collect::<Vec<_>>();
            if *rendered_thermal_sensor_rows.borrow() != sensor_signature {
                while let Some(row) = advanced_sensors_list.first_child() {
                    advanced_sensors_list.remove(&row);
                }
                thermal_sensor_controls.borrow_mut().clear();
                for (id, title, subtitle) in &sensor_rows {
                    let row = adw::ActionRow::new();
                    row.set_title(title);
                    row.set_subtitle(subtitle);
                    row.set_activatable(false);
                    let checkbox = gtk::CheckButton::new();
                    checkbox.set_tooltip_text(Some(
                        "Include this available temperature sensor in thermal history",
                    ));
                    checkbox.set_active(settings.thermal_history.selected_sensor_ids.contains(id));
                    let selected = settings.thermal_history.selected_sensor_ids.contains(id);
                    checkbox.set_sensitive(
                        selected
                            || (thermal_sensor_is_selectable(&t.thermal_sensors, id)
                                && settings.thermal_history.selected_sensor_ids.len()
                                    < rog_core::MAX_SELECTED_THERMAL_HISTORY_SENSORS),
                    );
                    row.add_suffix(&checkbox);
                    let shared = shared_clone.clone();
                    let syncing = thermal_sensor_selection_syncing.clone();
                    let sensor_id = id.clone();
                    checkbox.connect_toggled(move |checkbox| {
                        if syncing.get() {
                            return;
                        }
                        let active = checkbox.is_active();
                        match persist_settings_change(&shared, |settings| {
                            let selected = &mut settings.thermal_history.selected_sensor_ids;
                            if active {
                                if !selected.contains(&sensor_id)
                                    && selected.len() < rog_core::MAX_SELECTED_THERMAL_HISTORY_SENSORS
                                {
                                    selected.push(sensor_id.clone());
                                }
                            } else {
                                selected.retain(|id| id != &sensor_id);
                            }
                        }) {
                            Ok(settings) => {
                                if active
                                    && !settings
                                        .thermal_history
                                        .selected_sensor_ids
                                        .contains(&sensor_id)
                                {
                                    if let Ok(mut state) = shared.lock() {
                                        state.pending_toast = Some((
                                            format!(
                                                "Select at most {} additional temperature sensors for history.",
                                                rog_core::MAX_SELECTED_THERMAL_HISTORY_SENSORS
                                            ),
                                            true,
                                        ));
                                    }
                                    checkbox.set_active(false);
                                }
                            }
                            Err(error) => {
                                if let Ok(mut state) = shared.lock() {
                                    state.pending_toast = Some((error, true));
                                }
                                checkbox.set_active(!active);
                            }
                        }
                    });
                    advanced_sensors_list.append(&row);
                    thermal_sensor_controls
                        .borrow_mut()
                        .insert(id.clone(), (row, checkbox));
                }
                *rendered_thermal_sensor_rows.borrow_mut() = sensor_signature;
            } else {
                for (id, title, subtitle) in &sensor_rows {
                    if let Some((row, checkbox)) = thermal_sensor_controls.borrow().get(id) {
                        row.set_title(title);
                        row.set_subtitle(subtitle);
                        let selected = settings.thermal_history.selected_sensor_ids.contains(id);
                        thermal_sensor_selection_syncing.set(true);
                        checkbox.set_active(selected);
                        thermal_sensor_selection_syncing.set(false);
                        checkbox.set_sensitive(
                            selected
                                || (thermal_sensor_is_selectable(&t.thermal_sensors, id)
                                    && settings.thermal_history.selected_sensor_ids.len()
                                        < rog_core::MAX_SELECTED_THERMAL_HISTORY_SENSORS),
                        );
                    }
                }
            }
            if *rendered_thermal_diagnostics.borrow() != t.thermal_diagnostics {
                while let Some(row) = thermal_diagnostics_list.first_child() {
                    thermal_diagnostics_list.remove(&row);
                }
                if t.thermal_diagnostics.is_empty() {
                    let row = adw::ActionRow::new();
                    row.set_title("No advisory events recorded.");
                    row.set_activatable(false);
                    thermal_diagnostics_list.append(&row);
                } else {
                    for group in group_recent_thermal_diagnostics(&t.thermal_diagnostics, 20) {
                        let latest = &group[0];
                        let expander = gtk::Expander::new(Some(&format!(
                            "{} · {} observation{}",
                            latest.explanation,
                            group.len(),
                            if group.len() == 1 { "" } else { "s" }
                        )));
                        let details = gtk::ListBox::new();
                        details.set_selection_mode(gtk::SelectionMode::None);
                        details.add_css_class("boxed-list");
                        for event in &group {
                            let row = adw::ActionRow::new();
                            row.set_title(&format!(
                                "Observed at monotonic {} ms · {}",
                                event.timestamp_ms, event.severity
                            ));
                            row.set_subtitle(&format!(
                                "{} · {} · {}",
                                event.source, event.evidence, event.limitations
                            ));
                            row.set_activatable(false);
                            details.append(&row);
                        }
                        expander.set_child(Some(&details));
                        thermal_diagnostics_list.append(&expander);
                    }
                }
                *rendered_thermal_diagnostics.borrow_mut() = t.thermal_diagnostics.clone();
            }
            diag_service_nvidia.set_text(
                t.gpu_telemetry_status
                    .as_deref()
                    .unwrap_or("Optional provider unavailable"),
            );
            diag_sensor_cpu.set_text(if t.cpu_temp_c.is_some() {
                "Reporting"
            } else {
                "Unavailable"
            });
            diag_sensor_gpu.set_text(if t.gpu_temp_c.is_some() {
                "Reporting"
            } else {
                "Unavailable"
            });
            diag_sensor_fans.set_text(
                if t.fan_rows
                    .iter()
                    .any(|fan| fresh_telemetry_rpm(fan, now_ms()).is_some())
                {
                    "Fresh numeric samples available"
                } else {
                    "Unknown/Unavailable"
                },
            );
            diag_sensor_battery.set_text(if t.battery_percent.is_some() {
                "Reporting"
            } else {
                "Unavailable"
            });
            if let Some(v) = t.cpu_temp_c {
                cpu_card.set_value(format!("{v:.1}"));
                cpu_card.set_unit(Some("°C"));
                cpu_temp_gauge.set_temp(Some(v));
                live_cpu_temp_card.set_value(format!("{v:.1}"));
                live_cpu_temp_card.set_unit(Some("°C"));
                thermal_cpu.set_text(&format!("CPU  {v:.0}°C"));
            } else {
                cpu_card.set_value("--");
                cpu_card.set_unit(None);
                cpu_temp_gauge.set_temp(None);
                live_cpu_temp_card.set_value("—");
                live_cpu_temp_card.set_unit(None);
                thermal_cpu.set_text("CPU  —");
            }
            cpu_card.set_subtitle(cpu.as_ref().map(cpu_dashboard_summary).as_deref());

            if let Some(v) = t.gpu_temp_c {
                gpu_page_temp_card.set_value(format!("{v:.1}"));
                gpu_page_temp_card.set_unit(Some("°C"));
                gpu_page_temp_card.set_status_chip(Some("Telemetry available"));
            } else {
                gpu_page_temp_card.set_value("—");
                gpu_page_temp_card.set_unit(None);
                gpu_page_temp_card.set_status_chip(Some("Telemetry unavailable"));
            }
            if let Some(v) = dashboard_fresh_sample(t.gpu_temp_c, daemon_error.is_none()) {
                gpu_card.set_value(format!("{v:.1}"));
                gpu_card.set_unit(Some("°C"));
                gpu_temp_gauge.set_temp(Some(v));
                gpu_card.set_status_chip(Some("Telemetry available"));
                live_gpu_temp_card.set_value(format!("{v:.1}"));
                live_gpu_temp_card.set_unit(Some("°C"));
                thermal_gpu.set_text(&format!("GPU  {v:.0}°C"));
            } else {
                gpu_card.set_value("--");
                gpu_card.set_unit(None);
                gpu_temp_gauge.set_temp(None);
                gpu_card.set_status_chip(Some(if daemon_error.is_some() {
                    "Daemon offline"
                } else {
                    "Telemetry unavailable"
                }));
                live_gpu_temp_card.set_value("—");
                live_gpu_temp_card.set_unit(None);
                thermal_gpu.set_text("GPU  —");
            }
            gpu_card.set_subtitle(Some(&gpu_dashboard_summary(
                &t,
                gpu_mode.as_deref(),
                daemon_error.is_none(),
            )));
            if let Some(value) = t.gpu_usage_percent {
                gpu_page_usage_card.set_value(format!("{value:.0}"));
                gpu_page_usage_card.set_unit(Some("%"));
                gpu_page_usage_card.set_status_chip(Some("Reporting"));
            } else {
                gpu_page_usage_card.set_value("—");
                gpu_page_usage_card.set_unit(None);
                gpu_page_usage_card.set_status_chip(Some("Unavailable"));
            }
            if let Some(value) = dashboard_fresh_sample(t.gpu_usage_percent, daemon_error.is_none())
            {
                live_gpu_usage_card.set_value(format!("{value:.0}"));
                live_gpu_usage_card.set_unit(Some("%"));
                live_gpu_usage_card.set_status_chip(Some("Reporting"));
            } else {
                live_gpu_usage_card.set_value("—");
                live_gpu_usage_card.set_unit(None);
                live_gpu_usage_card.set_status_chip(Some("Unavailable"));
            }
            match (t.gpu_vram_used_bytes, t.gpu_vram_total_bytes) {
                (Some(used), Some(total)) if total > 0 => {
                    gpu_page_vram_card.set_value(format!(
                        "{:.1} / {:.1}",
                        used as f64 / 1024_f64.powi(3),
                        total as f64 / 1024_f64.powi(3)
                    ));
                    gpu_page_vram_card.set_unit(Some("GiB"));
                    gpu_page_vram_card.set_status_chip(Some("Reporting"));
                }
                _ => {
                    gpu_page_vram_card.set_value("—");
                    gpu_page_vram_card.set_unit(None);
                    gpu_page_vram_card.set_status_chip(Some("Unavailable"));
                }
            }
            if let Some(value) = t.gpu_power_w {
                gpu_page_power_card.set_value(format!("{value:.1}"));
                gpu_page_power_card.set_unit(Some("W"));
                gpu_page_power_card.set_status_chip(Some("Reporting"));
            } else {
                gpu_page_power_card.set_value("—");
                gpu_page_power_card.set_unit(None);
                gpu_page_power_card.set_status_chip(Some("Unavailable"));
            }
            gpu_page_core_clock.set_text(
                &t.gpu_core_clock_mhz
                    .map(|value| format!("{value} MHz"))
                    .unwrap_or_else(|| "Unavailable".to_string()),
            );
            gpu_page_memory_clock.set_text(
                &t.gpu_memory_clock_mhz
                    .map(|value| format!("{value} MHz"))
                    .unwrap_or_else(|| "Unavailable".to_string()),
            );
            gpu_page_telemetry_provider.set_text(
                t.gpu_telemetry_status
                    .as_deref()
                    .unwrap_or("NVIDIA telemetry is optional and currently unavailable."),
            );
            gpu_temp_gauge.set_speed_metrics(
                "Core Clock",
                t.gpu_core_clock_mhz.map(u64::from),
                Some("Memory Clock"),
                t.gpu_memory_clock_mhz.map(u64::from),
            );

            if let Some(v) = t.battery_percent {
                batt_card.set_value(format!("{v:.0}"));
                batt_card.set_unit(Some("%"));
            } else {
                batt_card.set_value("--");
                batt_card.set_unit(None);
            }
            let battery_chip = t.battery_state.map(|s| match s {
                BatteryState::Unknown => "Unknown".to_string(),
                BatteryState::Charging => "Charging".to_string(),
                BatteryState::Discharging => "Discharging".to_string(),
                BatteryState::Empty => "Empty".to_string(),
                BatteryState::Full => "Full".to_string(),
                BatteryState::PendingCharge => "Pending Charge".to_string(),
                BatteryState::PendingDischarge => "Pending Discharge".to_string(),
                BatteryState::NotCharging => "Not Charging".to_string(),
            });
            mode_power.set_text(match t.power_source {
                Some(PowerSource::Ac) => "AC",
                Some(PowerSource::Battery) => "Battery",
                None => "—",
            });
            mode_battery.set_text(battery_chip.as_deref().unwrap_or("—"));
            batt_card.set_status_chip(battery_chip.as_deref());
            battery_hero_card.set_status_chip(battery_chip.as_deref());
            if let Some(v) = t.battery_percent {
                battery_hero_card.set_value(format!("{v:.0}"));
                battery_hero_card.set_unit(Some("%"));
                battery_progress.set_fraction((v as f64 / 100.0).clamp(0.0, 1.0));
            } else {
                battery_hero_card.set_value("—");
                battery_hero_card.set_unit(None);
                battery_progress.set_fraction(0.0);
            }
            let battery_time = match t.battery_state {
                Some(BatteryState::Charging) => t
                    .battery_time_to_full_s
                    .map(|seconds| format!("{} until full", format_duration_short(seconds))),
                Some(BatteryState::Discharging) => t
                    .battery_time_to_empty_s
                    .map(|seconds| format!("{} remaining", format_duration_short(seconds))),
                _ => None,
            };
            let battery_source = match t.power_source {
                Some(PowerSource::Ac) if t.ac_online == Some(true) => "AC connected",
                Some(PowerSource::Ac) => "AC power",
                Some(PowerSource::Battery) => "Battery power",
                None => "Source unavailable",
            };
            let battery_hero_subtitle = battery_time
                .as_deref()
                .map(|time| format!("{battery_source} · {time}"))
                .unwrap_or_else(|| battery_source.to_string());
            battery_hero_card.set_subtitle(Some(&battery_hero_subtitle));

            let mut battery_summary = Vec::new();
            if let Some(state) = battery_chip.as_deref() {
                battery_summary.push(state.to_string());
            }
            if let Some(health) = t.battery_health_percent {
                battery_summary.push(format!("{health:.0}% health"));
            }
            if let Some(time) = battery_time.as_deref() {
                battery_summary.push(time.to_string());
            }
            let battery_summary =
                (!battery_summary.is_empty()).then(|| battery_summary.join(" · "));
            batt_card.set_subtitle(battery_summary.as_deref());

            system_card.set_value(match t.power_source {
                Some(PowerSource::Ac) => "AC Power",
                Some(PowerSource::Battery) => "Battery",
                None => "System",
            });
            system_card.set_unit(None);
            let system_battery = match (t.battery_percent, battery_chip.as_deref()) {
                (Some(percent), Some(state)) => format!("Battery {percent:.0}% · {state}"),
                (Some(percent), None) => format!("Battery {percent:.0}%"),
                (None, Some(state)) => format!("Battery · {state}"),
                (None, None) => "Battery state unavailable".to_string(),
            };
            system_card.set_subtitle(Some(&system_battery));

            power_card.set_value(match t.power_source {
                Some(PowerSource::Ac) => "AC".to_string(),
                Some(PowerSource::Battery) => "Battery".to_string(),
                None => "--".to_string(),
            });
            power_card.set_unit(None);
            let power_summary = match (t.power_source, t.battery_charge_power_w) {
                (Some(PowerSource::Ac), Some(watts)) => {
                    // This is the daemon's measured battery charge input, not an inferred draw.
                    format!("{watts:.1} W input")
                }
                (Some(PowerSource::Ac), None) => "Connected".to_string(),
                (Some(PowerSource::Battery), _) => "Discharging".to_string(),
                (None, _) => "Source unavailable".to_string(),
            };
            power_card.set_subtitle(Some(&power_summary));

            if let Some(percent) = t.mem_used_percent {
                memory_card.set_value(format!("{percent:.0}"));
                memory_card.set_unit(Some("%"));
                memory_card.set_subtitle(Some(&format!(
                    "{} / {}",
                    format_bytes_gib_opt(t.mem_used_bytes),
                    format_bytes_gib_opt(t.mem_total_bytes)
                )));
                memory_hero_card.set_value(format!("{percent:.0}"));
                memory_hero_card.set_unit(Some("% used"));
                memory_hero_card.set_subtitle(Some(&format!(
                    "{} used / {} total",
                    format_bytes_gib_opt(t.mem_used_bytes),
                    format_bytes_gib_opt(t.mem_total_bytes),
                )));
                memory_progress.set_fraction((percent as f64 / 100.0).clamp(0.0, 1.0));
                live_memory_card.set_value(format!("{percent:.0}"));
                live_memory_card.set_unit(Some("%"));
            } else {
                memory_card.set_value("—");
                memory_card.set_unit(None);
                memory_card.set_subtitle(Some("Not reported"));
                memory_hero_card.set_value("—");
                memory_hero_card.set_unit(None);
                memory_hero_card.set_subtitle(Some("Memory telemetry unavailable"));
                memory_progress.set_fraction(0.0);
                live_memory_card.set_value("—");
                live_memory_card.set_unit(None);
            }

            if t.fan_rows.is_empty() {
                fans_card.set_value("--");
                fans_card.set_unit(None);
                fans_card.set_subtitle(Some("No fan RPM sensors exposed"));
            } else {
                let sample_now_ms = now_ms();
                let reporting_count = t
                    .fan_rows
                    .iter()
                    .filter(|fan| fresh_telemetry_rpm(fan, sample_now_ms).is_some())
                    .count();
                let max_rpm = t
                    .fan_rows
                    .iter()
                    .filter_map(|fan| fresh_telemetry_rpm(fan, sample_now_ms))
                    .max();
                if let Some(max_rpm) = max_rpm {
                    fans_card.set_value(max_rpm.to_string());
                    fans_card.set_unit(Some("RPM"));
                } else {
                    fans_card.set_value("--");
                    fans_card.set_unit(None);
                }
                let count = t.fan_rows.len();
                let endpoint_word = if count == 1 {
                    "RPM endpoint"
                } else {
                    "RPM endpoints"
                };
                if reporting_count == count {
                    fans_card
                        .set_subtitle(Some(&format!("{count} readable numeric {endpoint_word}")));
                } else {
                    fans_card.set_subtitle(Some(&format!(
                        "{reporting_count} of {count} {endpoint_word} readable"
                    )));
                }
            }
            cooling_empty_hint.set_visible(t.fan_rows.is_empty());
            for (index, (row, title, rpm, state)) in dashboard_fan_rows.iter().enumerate() {
                if let Some(fan) = t.fan_rows.get(index) {
                    title.set_text(&fan.display_label);
                    if let Some(value) = fresh_telemetry_rpm(fan, now_ms()) {
                        rpm.set_text(&format!("{value} RPM"));
                        set_dashboard_status(state, state, "●", "status-ok");
                    } else {
                        rpm.set_text("Unavailable");
                        set_dashboard_status(state, state, "●", "status-info");
                    }
                    row.set_visible(true);
                } else {
                    row.set_visible(false);
                }
            }

            battery_health_card.set_value(
                t.battery_health_percent
                    .map(|v| format!("{v:.0}"))
                    .unwrap_or_else(|| "—".to_string()),
            );
            battery_health_card.set_unit(t.battery_health_percent.map(|_| "%"));
            if let Some((design, full_charge, unit)) =
                battery_capacity_display(t.battery_capacity, daemon_error.is_none())
            {
                battery_design_capacity_card.set_value(design);
                battery_design_capacity_card.set_unit(Some(unit));
                battery_design_capacity_card.set_status_chip(Some("Reporting"));
                battery_full_capacity_card.set_value(full_charge);
                battery_full_capacity_card.set_unit(Some(unit));
                battery_full_capacity_card.set_status_chip(Some("Reporting"));
            } else {
                battery_design_capacity_card.set_value("—");
                battery_design_capacity_card.set_unit(None);
                battery_design_capacity_card.set_status_chip(Some("Unavailable"));
                battery_full_capacity_card.set_value("—");
                battery_full_capacity_card.set_unit(None);
                battery_full_capacity_card.set_status_chip(Some("Unavailable"));
            }
            battery_cycles_card.set_value(
                t.battery_cycle_count
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "—".to_string()),
            );
            let active_power = match t.battery_state {
                Some(BatteryState::Charging) => t.battery_charge_power_w,
                _ => t.battery_discharge_power_w.or(t.battery_charge_power_w),
            };
            battery_power_card.set_value(
                active_power
                    .map(|v| format!("{v:.1}"))
                    .unwrap_or_else(|| "—".to_string()),
            );
            battery_power_card.set_unit(active_power.map(|_| "W"));
            battery_time_card.set_value(
                battery_time
                    .as_deref()
                    .and_then(|value| value.split_whitespace().next())
                    .unwrap_or("—"),
            );
            battery_time_card.set_subtitle(battery_time.as_deref());
            battery_source_card.set_value(match t.power_source {
                Some(PowerSource::Ac) => "AC",
                Some(PowerSource::Battery) => "Battery",
                None => "—",
            });
            battery_source_card.set_status_chip(t.ac_online.map(|online| {
                if online {
                    "Connected"
                } else {
                    "On battery"
                }
            }));

            // RAM.
            ram_total.set_text(&format_bytes_gib_opt(t.mem_total_bytes));
            ram_used.set_text(&format_used_ram(t.mem_used_bytes, t.mem_used_percent));
            ram_avail.set_text(&format_bytes_gib_opt(t.mem_available_bytes));
            ram_free.set_text(&format_bytes_gib_opt(t.mem_free_bytes));
            ram_cached.set_text(&format_bytes_gib_opt(t.mem_cached_bytes));
            ram_buffers.set_text(&format_bytes_gib_opt(t.mem_buffers_bytes));
            ram_shared.set_text(&format_bytes_gib_opt(t.mem_shared_bytes));
            ram_anon.set_text(&format_bytes_gib_opt(t.mem_anon_bytes));
            memory_cache_card.set_value(format_bytes_gib_opt(t.mem_cached_bytes));
            memory_shared_card.set_value(format_bytes_gib_opt(t.mem_shared_bytes));
            memory_buffers_card.set_value(format_bytes_gib_opt(t.mem_buffers_bytes));
            memory_swap_card.set_value(format_bytes_gib_opt(t.swap_used_bytes));
            memory_swap_card.set_subtitle(Some(&format!(
                "of {}",
                format_bytes_gib_opt(t.swap_total_bytes)
            )));

            ram_swap_total.set_text(&format_bytes_gib_opt(t.swap_total_bytes));
            ram_swap_used.set_text(&format_bytes_gib_opt(t.swap_used_bytes));
            ram_swap_free.set_text(&format_bytes_gib_opt(t.swap_free_bytes));
            ram_swap_in.set_text(&format_rate_pages_opt(t.swap_in_pages_per_s));
            ram_swap_out.set_text(&format_rate_pages_opt(t.swap_out_pages_per_s));
            ram_zram.set_text(&format_zram_opt(t.zram_used_bytes, t.zram_total_bytes));
            ram_zswap.set_text(&format_bool_opt(t.zswap_enabled));

            ram_psi_some.set_text(&format_psi_opt(
                t.psi_mem_some_avg10,
                t.psi_mem_some_avg60,
                t.psi_mem_some_avg300,
            ));
            ram_psi_full.set_text(&format_psi_opt(
                t.psi_mem_full_avg10,
                t.psi_mem_full_avg60,
                t.psi_mem_full_avg300,
            ));

            ram_active.set_text(&format_bytes_gib_opt(t.mem_active_bytes));
            ram_inactive.set_text(&format_bytes_gib_opt(t.mem_inactive_bytes));
            ram_slab.set_text(&format_bytes_gib_opt(t.mem_slab_bytes));
            ram_sreclaim.set_text(&format_bytes_gib_opt(t.mem_sreclaimable_bytes));
            ram_sunreclaim.set_text(&format_bytes_gib_opt(t.mem_sunreclaim_bytes));
            ram_mapped.set_text(&format_bytes_gib_opt(t.mem_mapped_bytes));
            ram_dirty.set_text(&format_bytes_mib_opt(t.mem_dirty_bytes));
            ram_writeback.set_text(&format_bytes_mib_opt(t.mem_writeback_bytes));
            ram_pagetables.set_text(&format_bytes_mib_opt(t.mem_pagetables_bytes));
            ram_kernelstack.set_text(&format_bytes_mib_opt(t.mem_kernelstack_bytes));

            let rows = t.mem_top_processes_rows.as_deref().unwrap_or_default();
            for (idx, (row, labels)) in ram_top_rows.iter().enumerate() {
                if let Some(p) = rows.get(idx) {
                    labels[0].set_text(&p.name);
                    labels[0].set_tooltip_text(Some(&p.name));
                    labels[1].set_text(&p.pid.to_string());
                    labels[2].set_text(&p.user);
                    labels[3].set_text(&format_bytes_human(p.rss_bytes));
                    labels[4].set_text(&format_bytes_human(p.swap_bytes));
                    row.set_visible(true);
                } else if idx == 0 {
                    labels[0].set_text("(n/a)");
                    for label in labels.iter().skip(1) {
                        label.set_text("");
                    }
                    row.set_visible(true);
                } else {
                    row.set_visible(false);
                }
            }

            let mut temp_entries: Vec<(String, String)> = t
                .temps_c
                .iter()
                .map(|(k, v)| (k.clone(), format!("{v:.1} °C")))
                .collect();
            temp_entries.sort_by(|a, b| a.0.cmp(&b.0));
            update_detail_rows(&detail_temp_rows, &temp_entries);
            details_temp_group.set_visible(!temp_entries.is_empty());

            let fan_entries: Vec<(String, String)> = if t.fan_rows.is_empty() {
                vec![(
                    "Fan telemetry".to_string(),
                    "Unavailable on this platform".to_string(),
                )]
            } else {
                t.fan_rows
                    .iter()
                    .map(|fan| {
                        (
                            fan.display_label.clone(),
                            fresh_telemetry_rpm(fan, now_ms())
                                .map(|rpm| format!("{rpm} rpm"))
                                .unwrap_or_else(|| "Unknown/Unavailable".to_string()),
                        )
                    })
                    .collect()
            };
            update_detail_rows_dynamic(
                &details_fan_group_ref,
                &mut detail_fan_rows_ref.borrow_mut(),
                &fan_entries,
            );
            details_fan_group_ref.set_visible(true);
        } else {
            diag_service_nvidia.set_text("Waiting for telemetry");
            diag_sensor_cpu.set_text("Waiting for telemetry");
            diag_sensor_gpu.set_text("Waiting for telemetry");
            diag_sensor_fans.set_text("Waiting for telemetry");
            diag_sensor_battery.set_text("Waiting for telemetry");
            gpu_temp_gauge.set_temp(None);
            gpu_temp_gauge.set_speed_metrics("Core Clock", None, Some("Memory Clock"), None);
            cpu_card.set_value("—");
            cpu_card.set_unit(None);
            cpu_card.set_subtitle(Some("Waiting for telemetry"));
            gpu_card.set_value("—");
            gpu_card.set_unit(None);
            gpu_card.set_subtitle(Some("Waiting for telemetry"));
            gpu_card.set_status_chip(Some("Pending"));
            batt_card.set_value("—");
            batt_card.set_unit(None);
            batt_card.set_subtitle(Some("Waiting for telemetry"));
            battery_design_capacity_card.set_value("—");
            battery_design_capacity_card.set_unit(None);
            battery_design_capacity_card.set_status_chip(Some("Unavailable"));
            battery_full_capacity_card.set_value("—");
            battery_full_capacity_card.set_unit(None);
            battery_full_capacity_card.set_status_chip(Some("Unavailable"));
            power_card.set_value("—");
            power_card.set_subtitle(Some("Waiting for telemetry"));
            fans_card.set_value("—");
            fans_card.set_unit(None);
            fans_card.set_subtitle(Some("Waiting for telemetry"));
            mode_power.set_text("—");
            mode_battery.set_text("—");
            system_card.set_value("Connecting");
            system_card.set_subtitle(Some("Waiting for system state"));
            thermal_cpu.set_text("CPU  —");
            thermal_gpu.set_text("GPU  —");
            cooling_empty_hint.set_visible(true);
            for (row, _, _, _) in &dashboard_fan_rows {
                row.set_visible(false);
            }
            gpu_page_temp_card.set_value("—");
            gpu_page_temp_card.set_unit(None);
            for card in [
                &gpu_page_usage_card,
                &gpu_page_vram_card,
                &gpu_page_power_card,
            ] {
                card.set_value("—");
                card.set_unit(None);
                card.set_status_chip(Some("Pending"));
            }
            gpu_page_core_clock.set_text("Unavailable");
            gpu_page_memory_clock.set_text("Unavailable");
            gpu_page_telemetry_provider.set_text("Waiting for daemon telemetry...");
            battery_hero_card.set_value("—");
            battery_hero_card.set_unit(None);
            battery_hero_card.set_subtitle(Some("Battery telemetry unavailable"));
            battery_progress.set_fraction(0.0);
            memory_card.set_value("—");
            memory_card.set_unit(None);
            memory_hero_card.set_value("—");
            memory_hero_card.set_unit(None);
            memory_hero_card.set_subtitle(Some("Memory telemetry unavailable"));
            memory_progress.set_fraction(0.0);
            live_cpu_temp_card.set_value("—");
            live_cpu_temp_card.set_unit(None);
            live_gpu_temp_card.set_value("—");
            live_gpu_temp_card.set_unit(None);
            live_gpu_usage_card.set_value("—");
            live_gpu_usage_card.set_unit(None);
            live_gpu_usage_card.set_status_chip(Some("Unavailable"));
            live_cpu_power_card.set_value("—");
            live_cpu_power_card.set_unit(None);
            live_cpu_power_card.set_status_chip(Some("Unavailable"));
            live_memory_card.set_value("—");
            live_memory_card.set_unit(None);
        }

        render_cpu_package_power_cards(
            &cpu_card_power,
            &live_cpu_power_card,
            cpu.as_ref(),
            daemon_error.is_none(),
            now_ms(),
            cpu_caps.has_package_power,
        );

        // CPU page + cards.
        if let Some(cpu_data) = cpu.as_ref() {
            if let Some(v) = cpu_data.temp_c {
                cpu_card_temp.set_value(format!("{v:.1}"));
                cpu_card_temp.set_unit(Some("°C"));
            } else {
                cpu_card_temp.set_value("--");
                cpu_card_temp.set_unit(None);
            }
            if let Some(v) = cpu_data.usage_percent {
                cpu_card_usage.set_value(format!("{v:.0}"));
                cpu_card_usage.set_unit(Some("%"));
                live_cpu_usage_card.set_value(format!("{v:.0}"));
                live_cpu_usage_card.set_unit(Some("%"));
            } else {
                cpu_card_usage.set_value("--");
                cpu_card_usage.set_unit(None);
                live_cpu_usage_card.set_value("—");
                live_cpu_usage_card.set_unit(None);
            }
            if let Some(v) = cpu_data.avg_freq_mhz {
                cpu_card_clock.set_value(format!("{:.2}", v / 1000.0));
                cpu_card_clock.set_unit(Some("GHz"));
            } else {
                cpu_card_clock.set_value("--");
                cpu_card_clock.set_unit(None);
            }
            cpu_temp_gauge.set_speed_metrics(
                "Avg Clock",
                cpu_data.avg_freq_mhz.map(|mhz| mhz.round().max(0.0) as u64),
                None,
                None,
            );
            cpu_card_temp.set_status_chip(cpu_data.status.as_deref());
            cpu_card.set_status_chip(cpu_data.status.as_deref().or(Some("Telemetry available")));

            cpu_scaling_driver
                .set_text(cpu_caps.scaling_driver.as_deref().unwrap_or("Not detected"));
            cpu_cpu_count.set_text(&cpu_caps.cpu_count.to_string());
            cpu_thread_count.set_text(&cpu_caps.thread_count.to_string());

            let turbo_writable = cpu_caps.control_actionable(CpuControlKind::Boost);
            let power_mode_writable = cpu_caps.control_actionable(CpuControlKind::PowerMode);
            let governor_writable = cpu_caps.control_actionable(CpuControlKind::Governor);
            let epp_writable = cpu_caps.control_actionable(CpuControlKind::Epp);
            let freq_limits_writable = cpu_caps.control_actionable(CpuControlKind::FreqLimits);
            let core_online_writable = cpu_caps.control_actionable(CpuControlKind::CoreOnline);
            let quick_sensitive = turbo_writable || power_mode_writable || freq_limits_writable;
            let turbo_available_text = match cpu_data.turbo_boost_enabled {
                Some(true) => "Currently enabled. Toggle to stage a change.".to_string(),
                Some(false) => "Currently disabled. Toggle to stage a change.".to_string(),
                None => "Toggle turbo boost and apply when ready.".to_string(),
            };
            let power_preset_subtitle = cpu_power_preset_summary(cpu_data);
            let min_limit_subtitle = format!(
                "Current minimum: {}. Drag to stage a new limit.",
                format_cpu_freq_value(cpu_data.min_freq_mhz)
            );
            let max_limit_subtitle = format!(
                "Current maximum: {}. Drag to stage a new limit.",
                format_cpu_freq_value(cpu_data.max_freq_mhz)
            );
            let governor_subtitle = if let Some(governor) = cpu_data.governor.as_deref() {
                format!("Current: {governor}. Choose a governor to apply.")
            } else {
                "Choose the active CPU governor.".to_string()
            };
            let epp_subtitle = if let Some(epp) = cpu_data.epp.as_deref() {
                format!("Current: {epp}. Choose an EPP value to apply.")
            } else {
                "Choose the energy performance preference.".to_string()
            };

            cpu_turbo_switch.set_sensitive(turbo_writable);
            if let Some(v) = cpu_turbo_edit.draft {
                control_draft_syncing.set(true);
                cpu_turbo_switch.set_active(v);
                control_draft_syncing.set(false);
            }
            cpu_turbo_row.set_subtitle(&cpu_control_subtitle(
                &cpu_caps,
                CpuControlKind::Boost,
                &turbo_available_text,
                "Turbo boost control is not supported on this system.",
            ));

            cpu_power_quiet.set_sensitive(power_mode_writable);
            cpu_power_balanced.set_sensitive(power_mode_writable);
            cpu_power_perf.set_sensitive(power_mode_writable);
            cpu_apply_quick.set_sensitive(quick_sensitive);
            cpu_apply_quick.set_label(
                if cpu_controls_require_authorization(
                    &cpu_caps,
                    &[
                        CpuControlKind::Boost,
                        CpuControlKind::PowerMode,
                        CpuControlKind::FreqLimits,
                    ],
                ) {
                    "Unlock & Apply"
                } else {
                    "Apply"
                },
            );
            cpu_power_row.set_subtitle(&cpu_control_subtitle(
                &cpu_caps,
                CpuControlKind::PowerMode,
                &power_preset_subtitle,
                "Power mode presets are not supported on this system.",
            ));
            cpu_min_scale.set_sensitive(freq_limits_writable && cpu_caps.has_min_freq_limit);
            cpu_max_scale.set_sensitive(freq_limits_writable && cpu_caps.has_max_freq_limit);
            cpu_min_row.set_subtitle(&cpu_control_subtitle(
                &cpu_caps,
                CpuControlKind::FreqLimits,
                &min_limit_subtitle,
                "Minimum frequency limits are not supported on this system.",
            ));
            cpu_max_row.set_subtitle(&cpu_control_subtitle(
                &cpu_caps,
                CpuControlKind::FreqLimits,
                &max_limit_subtitle,
                "Maximum frequency limits are not supported on this system.",
            ));
            cpu_apply_row.set_subtitle(&cpu_quick_apply_subtitle(&cpu_caps));
            if let Some((min_mhz, max_mhz)) = cpu_freq_limits_edit.draft {
                control_draft_syncing.set(true);
                if let Some(v) = min_mhz {
                    cpu_min_scale.set_value(v as f64);
                }
                if let Some(v) = max_mhz {
                    cpu_max_scale.set_value(v as f64);
                }
                control_draft_syncing.set(false);
            }

            control_draft_syncing.set(true);
            match cpu_power_mode_edit.draft.as_deref() {
                Some("Quiet") => {
                    cpu_power_quiet.set_active(true);
                }
                Some("Performance") => {
                    cpu_power_perf.set_active(true);
                }
                _ => {
                    cpu_power_balanced.set_active(true);
                }
            }
            control_draft_syncing.set(false);

            cpu_governor_combo.set_sensitive(governor_writable && cpu_caps.has_governor);
            cpu_epp_combo.set_sensitive(epp_writable && cpu_caps.has_epp);
            cpu_governor_row.set_subtitle(&cpu_control_subtitle(
                &cpu_caps,
                CpuControlKind::Governor,
                &governor_subtitle,
                "Governor control is not supported on this system.",
            ));
            cpu_epp_row.set_subtitle(&cpu_control_subtitle(
                &cpu_caps,
                CpuControlKind::Epp,
                &epp_subtitle,
                "Energy Performance Preference is not supported on this system.",
            ));
            cpu_apply_policy.set_sensitive(governor_writable || epp_writable);
            cpu_apply_policy.set_label(
                if cpu_controls_require_authorization(
                    &cpu_caps,
                    &[CpuControlKind::Governor, CpuControlKind::Epp],
                ) {
                    "Unlock & Apply"
                } else {
                    "Apply"
                },
            );
            cpu_apply_policy_row.set_subtitle(&cpu_policy_apply_subtitle(&cpu_caps));

            {
                let mut last = last_cpu_governors.borrow_mut();
                if *last != cpu_caps.governor_choices {
                    cpu_governor_combo.remove_all();
                    for gov in &cpu_caps.governor_choices {
                        cpu_governor_combo.append(Some(gov), gov);
                    }
                    *last = cpu_caps.governor_choices.clone();
                }
            }
            {
                let mut last = last_cpu_epp.borrow_mut();
                if *last != cpu_caps.epp_choices {
                    cpu_epp_combo.remove_all();
                    for epp in &cpu_caps.epp_choices {
                        cpu_epp_combo.append(Some(epp), epp);
                    }
                    *last = cpu_caps.epp_choices.clone();
                }
            }
            control_draft_syncing.set(true);
            if let Some(ref gov) = cpu_governor_edit.draft {
                cpu_governor_combo.set_active_id(Some(gov));
            }
            if let Some(ref epp) = cpu_epp_edit.draft {
                cpu_epp_combo.set_active_id(Some(epp));
            }
            control_draft_syncing.set(false);

            cpu_read_only_banner.set_revealed(cpu_has_access_issue(&cpu_caps));
            cpu_read_only_banner.set_title(&cpu_banner_title(&cpu_caps));

            let mut table = String::new();
            table
                .push_str("CPU  PCORE  THR   POL   ONLINE  USAGE%  CUR(GHz)  MIN(GHz)  MAX(GHz)\n");
            table.push_str(
                "------------------------------------------------------------------------\n",
            );
            for core in &cpu_data.per_core {
                let thread_label = format_cpu_thread_position(core.thread_index, core.thread_count);
                table.push_str(&format!(
                    "{:<3}  {:<5}  {:<4}  {:<4}  {:<6}  {:>6}  {:>8}  {:>8}  {:>8}\n",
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
                        .map(|v| format!("{:.2}", v as f32 / 1000.0))
                        .unwrap_or_else(|| "-".to_string()),
                    core.min_freq_mhz
                        .map(|v| format!("{:.2}", v as f32 / 1000.0))
                        .unwrap_or_else(|| "-".to_string()),
                    core.max_freq_mhz
                        .map(|v| format!("{:.2}", v as f32 / 1000.0))
                        .unwrap_or_else(|| "-".to_string()),
                ));
            }
            cpu_per_core_buffer.set_text(&table);

            while let Some(child) = cpu_core_toggle_box.first_child() {
                cpu_core_toggle_box.remove(&child);
            }
            for core in &cpu_data.per_core {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                row.add_css_class("cpu-toggle-row");
                let label_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
                label_box.set_hexpand(true);

                let title = gtk::Label::new(Some(&format!("Logical CPU {}", core.logical_cpu_id)));
                title.set_xalign(0.0);
                title.add_css_class("cpu-toggle-title");

                let subtitle = gtk::Label::new(Some(&cpu_toggle_row_subtitle(
                    core,
                    &cpu_caps,
                    core_online_writable,
                )));
                subtitle.set_xalign(0.0);
                subtitle.set_wrap(true);
                subtitle.add_css_class("dim-label");
                subtitle.add_css_class("cpu-toggle-subtitle");
                subtitle.set_hexpand(true);

                label_box.append(&title);
                label_box.append(&subtitle);

                let switch = gtk::Switch::new();
                switch.set_active(core.online);
                switch.set_valign(gtk::Align::Center);
                let allow_toggle =
                    cpu_caps.has_core_online && core_online_writable && core.logical_cpu_id != 0;
                switch.set_sensitive(allow_toggle);
                switch.set_tooltip_text(Some(if core.logical_cpu_id == 0 {
                    "CPU 0 stays online."
                } else if !cpu_caps.has_core_online {
                    "This platform does not expose logical CPU online/offline control."
                } else if !core_online_writable {
                    "Readable, but not writable by the current user."
                } else if core.online {
                    "Turn this logical CPU off after confirmation."
                } else {
                    "Bring this logical CPU back online after confirmation."
                }));
                if allow_toggle {
                    let shared = shared_clone.clone();
                    let win = win_clone.clone();
                    let core_id = core.logical_cpu_id;
                    let core_for_dialog = core.clone();
                    let original_online = core.online;
                    switch.connect_active_notify(move |sw| {
                        let desired_online = sw.is_active();
                        if desired_online == original_online {
                            return;
                        }
                        let dialog = adw::MessageDialog::new(
                            Some(&win),
                            Some(cpu_toggle_dialog_title(desired_online)),
                            Some(&cpu_toggle_dialog_body(&core_for_dialog, desired_online)),
                        );
                        dialog.add_responses(&[
                            ("cancel", "Keep Current State"),
                            ("apply", "Apply Change"),
                        ]);
                        dialog.set_close_response("cancel");
                        dialog.set_default_response(Some("cancel"));

                        let shared_apply = shared.clone();
                        let sw_apply = sw.clone();
                        dialog.connect_response(Some("apply"), move |d, _| {
                            if let Ok(mut st) = shared_apply.lock() {
                                st.pending_cpu_actions.push(PendingCpuAction::CoreOnline {
                                    core_id,
                                    online: desired_online,
                                });
                                st.action_error = None;
                            }
                            d.close();
                            sw_apply.set_sensitive(false);
                        });

                        let sw_cancel = sw.clone();
                        dialog.connect_response(Some("cancel"), move |d, _| {
                            sw_cancel.set_active(original_online);
                            d.close();
                        });
                        dialog.present();
                    });
                }
                row.append(&label_box);
                row.append(&switch);
                cpu_core_toggle_box.append(&row);
            }

            cpu_access_report.set_text(&cpu_access_report_text(&cpu_caps));
        } else {
            cpu_card_temp.set_value("--");
            cpu_card_usage.set_value("--");
            cpu_card_clock.set_value("--");
            cpu_card.set_status_chip(Some("Telemetry unavailable"));
            live_cpu_usage_card.set_value("—");
            live_cpu_usage_card.set_unit(None);
            cpu_temp_gauge.set_speed_metrics("Avg Clock", None, None, None);
            cpu_read_only_banner.set_revealed(false);
            cpu_per_core_buffer.set_text("Logical CPU / thread telemetry unavailable.");
            cpu_access_report.set_text(&cpu_access_report_text(&cpu_caps));
        }

        let full_diagnostics = if caps_text.is_empty() {
            "Loading diagnostics...".to_string()
        } else {
            format!(
                "{caps_text}\n\n{}",
                privilege_diagnostics_text(
                    privileged_status.as_ref(),
                    &cpu_caps,
                    &fan_state,
                    lighting.as_ref(),
                    &caps,
                )
            )
        };
        update_diagnostics_buffer(&diag_buffer, &diag_scroller, &full_diagnostics);

        if daemon_error.is_some() {
            status_label.set_text(
                "rog-helperd is not reachable on the current session. Open Diagnostics for DBus endpoint details.",
            );
        } else if let Some(ref e) = action_error_txt {
            status_label.set_text(&friendly_action_error(e));
        } else {
            status_label.set_text("");
        }

        let support_messages = support_messages(&caps, &cpu_caps);
        let profile_read_failed = warning_detail(&warnings, "profile read failed: ");
        let gpu_mode_read_failed = warning_detail(&warnings, "GPU mode read failed: ");
        let charge_limit_read_failed = warning_detail(&warnings, "charge limit read failed: ");

        let missing_services = setup_status.control_issue_count();
        let control_state = if available_controls > 0 {
            format!("{available_controls} available")
        } else {
            "Read-only".to_string()
        };
        system_state_details.set_text(&format!(
            "Controls  {control_state}  ·  Items to review  {missing_services}"
        ));

        let health_warning_count = support_messages.len() + warnings.len();
        if health_warning_count == 0 {
            set_dashboard_status(
                &health_warnings_indicator,
                &health_warnings,
                "None",
                "status-ok",
            );
        } else {
            set_dashboard_status(
                &health_warnings_indicator,
                &health_warnings,
                &health_warning_count.to_string(),
                "status-warning",
            );
        }

        if daemon_error.is_some() {
            warning_banner.remove_css_class("warning-info");
            warning_banner.remove_css_class("warning-warning");
            warning_banner.remove_css_class("warning-error");
            warning_banner.add_css_class("warning-error");
            warning_banner.set_title("rog-helperd is disconnected");
            warning_banner.set_button_label(Some("Open Diagnostics"));
            warning_subtitle.set_text("Live telemetry and controls are currently unavailable.");
            warning_subtitle.set_visible(true);
            warning_banner.set_revealed(true);
            warning_area.set_visible(true);
            open_diagnostics_button.set_visible(false);
        } else if daemon_identity.is_stale() {
            warning_banner.remove_css_class("warning-info");
            warning_banner.remove_css_class("warning-error");
            warning_banner.add_css_class("warning-warning");
            warning_banner.set_title("ROG Helper was updated");
            warning_banner.set_button_label(Some("Open Setup"));
            warning_subtitle.set_text(
                "The session service is still running an older version. Restart it from Setup & Access; no reboot or administrator access is required.",
            );
            warning_subtitle.set_visible(true);
            warning_banner.set_revealed(true);
            warning_area.set_visible(true);
            open_diagnostics_button.set_visible(false);
        } else if setup_status.control_issue_count() > 0 {
            warning_banner.remove_css_class("warning-info");
            warning_banner.remove_css_class("warning-error");
            warning_banner.add_css_class("warning-warning");
            warning_banner.set_title(&format!(
                "{} items need review",
                setup_status.control_issue_count()
            ));
            warning_banner.set_button_label(Some("Review"));
            warning_subtitle.set_text(
                "Telemetry is still available. Review optional dependencies and permissions in Setup & Access.",
            );
            warning_subtitle.set_visible(true);
            warning_banner.set_revealed(true);
            warning_area.set_visible(true);
            open_diagnostics_button.set_visible(false);
        } else if !warnings.is_empty() {
            warning_banner.remove_css_class("warning-info");
            warning_banner.remove_css_class("warning-error");
            warning_banner.add_css_class("warning-warning");
            warning_banner.set_title("Some readings need attention");
            warning_banner.set_button_label(Some("Open Diagnostics"));
            warning_subtitle.set_text(if warnings.len() == 1 {
                &warnings[0]
            } else {
                "Multiple telemetry warnings were reported. Open Diagnostics for details."
            });
            warning_subtitle.set_visible(true);
            warning_banner.set_revealed(true);
            warning_area.set_visible(true);
            open_diagnostics_button.set_visible(false);
        } else {
            warning_banner.remove_css_class("warning-warning");
            warning_banner.remove_css_class("warning-error");
            warning_banner.add_css_class("warning-info");
            warning_banner.set_revealed(false);
            warning_subtitle.set_visible(false);
            warning_subtitle.set_text("");
            warning_area.set_visible(false);
            open_diagnostics_button.set_visible(false);
        }

        profile_quiet.set_sensitive(caps.profile_access.is_available());
        profile_balanced.set_sensitive(caps.profile_access.is_available());
        profile_turbo.set_sensitive(caps.profile_access.is_available());
        gpu_page_profile_combo.set_sensitive(caps.profile_access.is_available());
        gpu_page_profile_apply.set_sensitive(caps.profile_access.is_available());
        if caps.profile_access.is_available() {
            if let Some(current) = profile_edit.draft.as_deref().or(profile.as_deref()) {
                control_draft_syncing.set(true);
                if profile_name_is(current, "silent") {
                    profile_quiet.set_active(true);
                } else if profile_name_is(current, "balanced") {
                    profile_balanced.set_active(true);
                } else if profile_name_is(current, "turbo")
                    || profile_name_is(current, "performance")
                {
                    profile_turbo.set_active(true);
                }
                profile_row.set_subtitle(&format!("Current: {current}"));
                gpu_page_current_profile.set_text(current);
                gpu_page_profile_card.set_value(current);
                gpu_page_profile_card.set_status_chip(Some("Available"));
                if profile_name_is(current, "silent") {
                    gpu_page_profile_combo.set_active_id(Some("Silent"));
                } else if profile_name_is(current, "balanced") {
                    gpu_page_profile_combo.set_active_id(Some("Balanced"));
                } else if profile_name_is(current, "turbo")
                    || profile_name_is(current, "performance")
                {
                    gpu_page_profile_combo.set_active_id(Some("Turbo"));
                }
                control_draft_syncing.set(false);
                profile_row.set_subtitle(&format!("Current: {current}"));
            } else if profile_read_failed.is_some() {
                profile_row
                    .set_subtitle("Profile detected, but the current value could not be read.");
            } else {
                profile_row.set_subtitle("Quiet / Balanced / Turbo");
            }
            gpu_page_current_profile.set_text(&feature_state_value(
                profile.as_deref(),
                &caps.profile_access,
                profile_read_failed,
            ));
            if profile.is_none() {
                gpu_page_profile_card.set_value("—");
                gpu_page_profile_card.set_subtitle(Some("Current profile not reported"));
            }
            gpu_page_profile_row.set_subtitle("Apply profile through daemon");
        } else {
            profile_row.set_subtitle(&dashboard_control_subtitle(
                &caps.profile_access,
                "Quiet / Balanced / Turbo",
            ));
            gpu_page_current_profile.set_text(&feature_state_value(
                None,
                &caps.profile_access,
                profile_read_failed,
            ));
            gpu_page_profile_card.set_value("—");
            gpu_page_profile_card.set_subtitle(Some(&feature_value_label(&caps.profile_access)));
            gpu_page_profile_card
                .set_status_chip(Some(feature_status_label(caps.profile_access.status)));
            gpu_page_profile_row.set_subtitle(&feature_control_subtitle(
                &caps.profile_access,
                "Apply profile through daemon",
            ));
        }

        if *last_gpu_supported_modes.borrow() != caps.gpu_supported_modes {
            let mode_refs = caps
                .gpu_supported_modes
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            let model = gtk::StringList::new(&mode_refs);
            gpu_mode_dropdown.set_model(Some(&model));
            gpu_page_mode_combo.remove_all();
            for mode in &caps.gpu_supported_modes {
                gpu_page_mode_combo.append(Some(mode), mode);
            }
            *last_gpu_supported_modes.borrow_mut() = caps.gpu_supported_modes.clone();
        }

        gpu_mode_row.set_visible(true);
        gpu_page_mode_combo.set_sensitive(caps.gpu_mode_access.is_available());
        gpu_page_mode_apply.set_sensitive(caps.gpu_mode_access.is_available());
        if caps.gpu_mode_access.is_available() {
            gpu_mode_dropdown.set_sensitive(true);
            gpu_apply_button.set_sensitive(true);
            if let Some(current) = gpu_mode_edit.draft.as_deref().or(gpu_mode.as_deref()) {
                control_draft_syncing.set(true);
                if let Some(index) = gpu_mode_index_in_supported(current, &caps.gpu_supported_modes)
                {
                    gpu_mode_dropdown.set_selected(index as u32);
                }
                gpu_mode_row.set_subtitle(&format!("Current: {current}"));
                gpu_page_mode_card.set_value(current);
                gpu_page_mode_card.set_status_chip(Some("Available"));
                if let Some(index) = gpu_mode_index_in_supported(current, &caps.gpu_supported_modes)
                {
                    gpu_page_mode_combo.set_active_id(Some(&caps.gpu_supported_modes[index]));
                }
                control_draft_syncing.set(false);
            } else if gpu_mode_read_failed.is_some() {
                gpu_mode_row
                    .set_subtitle("GPU mode is detected, but the current value could not be read.");
            } else {
                gpu_mode_row.set_subtitle("Select mode and apply");
            }
            gpu_page_current_mode.set_text(&feature_state_value(
                gpu_mode.as_deref(),
                &caps.gpu_mode_access,
                gpu_mode_read_failed,
            ));
            if gpu_mode.is_none() {
                gpu_page_mode_card.set_value("—");
                gpu_page_mode_card.set_subtitle(Some("Current mode not reported"));
            }
            gpu_page_switch_hint.set_text(&gpu_switch_hint_text(&caps, &warnings));
            gpu_page_mode_row.set_subtitle("Apply GPU mode through daemon");
        } else {
            gpu_mode_dropdown.set_sensitive(false);
            gpu_apply_button.set_sensitive(false);
            gpu_mode_row.set_subtitle(&dashboard_control_subtitle(
                &caps.gpu_mode_access,
                "Select mode and apply",
            ));
            gpu_page_current_mode.set_text(&feature_state_value(
                None,
                &caps.gpu_mode_access,
                gpu_mode_read_failed,
            ));
            gpu_page_mode_card.set_value("—");
            gpu_page_mode_card.set_subtitle(Some(&feature_value_label(&caps.gpu_mode_access)));
            gpu_page_mode_card
                .set_status_chip(Some(feature_status_label(caps.gpu_mode_access.status)));
            gpu_page_switch_hint.set_text(&gpu_switch_hint_text(&caps, &warnings));
            gpu_page_mode_row.set_subtitle(&feature_control_subtitle(
                &caps.gpu_mode_access,
                "Apply GPU mode through daemon",
            ));
        }

        if !caps.profile_access.is_available() {
            gpu_page_profile_card.set_subtitle(Some("See Control Dependencies"));
            gpu_page_profile_card.set_status_chip(Some("Control unavailable"));
            gpu_page_profile_row.set_subtitle("Unavailable · see Control Dependencies");
        }
        if !caps.gpu_mode_access.is_available() {
            gpu_page_mode_card.set_subtitle(Some("See Control Dependencies"));
            gpu_page_mode_card.set_status_chip(Some("Control unavailable"));
            gpu_page_mode_row.set_subtitle("Unavailable · see Control Dependencies");
        }

        battery_charge_group.set_description(Some(battery_limit_backend_description(
            &caps.battery_limit_backend,
            caps.battery_limit_direct_write,
            caps.battery_limit_privileged_write,
        )));
        charge_limit_row.set_visible(true);
        if caps.charge_limit_access.is_available() {
            let selected_limit = battery_limit_edit.draft.or(battery_limit);
            let battery_applying = battery_limit_edit.applying.is_some();
            battery_edit_syncing.set(true);
            if let Some(limit) = selected_limit {
                charge_limit_spin.set_value(limit as f64);
                battery_charge_spin.set_value(limit as f64);
            }
            battery_edit_syncing.set(false);
            let battery_dirty = battery_limit_edit.is_dirty();
            charge_limit_spin.set_sensitive(!battery_applying);
            battery_charge_spin.set_sensitive(!battery_applying);
            charge_apply_button.set_sensitive(battery_dirty && !battery_applying);
            battery_charge_apply.set_sensitive(battery_dirty && !battery_applying);
            charge_reset_button.set_sensitive(battery_dirty && !battery_applying);
            battery_charge_reset.set_sensitive(battery_dirty && !battery_applying);
            let battery_authorization_required = caps.battery_limit_backend == "power_supply_sysfs"
                && caps.battery_limit_privileged_write
                && caps.battery_limit_authorization != "authorized";
            battery_charge_apply.set_label(if battery_authorization_required {
                "Unlock & Apply"
            } else {
                "Apply"
            });
            charge_apply_button.set_label(if battery_authorization_required {
                "Unlock & Apply"
            } else {
                "Apply"
            });
            if let Some(limit) = battery_limit {
                let detail = selected_limit
                    .filter(|selected| *selected != limit)
                    .map(|selected| format!("Current: {limit}% · Pending: {selected}%"))
                    .unwrap_or_else(|| format!("Current: {limit}%"));
                charge_limit_row.set_subtitle(&detail);
                battery_charge_row.set_subtitle(&detail.replace("Current:", "Current limit:"));
            } else if charge_limit_read_failed.is_some() {
                charge_limit_row.set_subtitle(
                    "Charge limit is detected, but the current value could not be read.",
                );
                battery_charge_row.set_subtitle(
                    "Charge limit is detected, but the current value could not be read.",
                );
            } else {
                charge_limit_row.set_subtitle("Set desired limit and apply");
                battery_charge_row.set_subtitle("Set desired limit and apply");
            }
        } else {
            charge_limit_spin.set_sensitive(false);
            charge_apply_button.set_sensitive(false);
            charge_reset_button.set_sensitive(false);
            battery_charge_spin.set_sensitive(false);
            battery_charge_apply.set_sensitive(false);
            battery_charge_reset.set_sensitive(false);
            charge_limit_row.set_subtitle(&dashboard_control_subtitle(
                &caps.charge_limit_access,
                "Set desired limit and apply",
            ));
            battery_charge_row.set_subtitle(&feature_control_subtitle(
                &caps.charge_limit_access,
                "Set desired limit and apply",
            ));
        }

        if let Some(ref msg) = action_error_txt {
            gpu_page_last_action.set_text(&friendly_action_error(msg));
        } else if daemon_error.is_some() {
            gpu_page_last_action.set_text("Daemon unavailable.");
        } else {
            gpu_page_last_action.set_text(&gpu_status_summary(&caps, &warnings));
        }

        let has_kbd_backlight = caps.has_kbd_backlight
            || lighting
                .as_ref()
                .is_some_and(|lighting| lighting.supports_brightness);
        kbd_backlight_row.set_visible(has_kbd_backlight);
        if has_kbd_backlight {
            if let Some(ref l) = lighting {
                kbd_brightness_spin.set_range(0.0, l.max_brightness as f64);
                let selected_brightness = keyboard_brightness_edit.draft.unwrap_or(l.brightness);
                keyboard_brightness_edit_syncing.set(true);
                kbd_brightness_spin.set_value(selected_brightness as f64);
                keyboard_brightness_edit_syncing.set(false);
                let can_set_brightness = l.can_set && l.supports_brightness;
                let brightness_dirty = keyboard_brightness_edit.is_dirty();
                let brightness_applying = keyboard_brightness_edit.applying.is_some();
                kbd_brightness_spin.set_sensitive(can_set_brightness && !brightness_applying);
                kbd_apply_button
                    .set_sensitive(can_set_brightness && brightness_dirty && !brightness_applying);
                kbd_reset_button.set_sensitive(brightness_dirty && !brightness_applying);
                if l.authorization_required {
                    kbd_backlight_row.set_subtitle(
                        "Administrator access required to change keyboard lighting. Apply opens the PolicyKit prompt.",
                    );
                } else if can_set_brightness {
                    kbd_backlight_row.set_subtitle("Adjust brightness");
                } else {
                    kbd_backlight_row
                        .set_subtitle(&feature_control_subtitle(&caps.kbd_backlight_access, ""));
                }
            } else {
                kbd_brightness_spin.set_sensitive(false);
                kbd_apply_button.set_sensitive(false);
                kbd_reset_button.set_sensitive(false);
                kbd_backlight_row
                    .set_subtitle(&feature_control_subtitle(&caps.kbd_backlight_access, ""));
            }
        }

        let endpoint_entries: Vec<(String, String)> = caps
            .endpoints
            .iter()
            .take(6)
            .enumerate()
            .map(|(idx, endpoint)| (format!("Endpoint {}", idx + 1), endpoint.clone()))
            .collect();
        update_detail_rows(&detail_endpoint_rows, &endpoint_entries);
        details_endpoints_group.set_visible(!endpoint_entries.is_empty());

        // Lighting page (capability-driven).
        lighting_availability.set_text(&lighting_availability_label(
            lighting.as_ref(),
            &caps.kbd_backlight_access,
        ));
        if let Some(ref l) = lighting {
            let successful_apply =
                lighting_apply_success_revision != last_lighting_apply_success.get();
            let reported_identity = LightingControlIdentity::from(l);
            let identity_changed =
                lighting_draft_identity.borrow().as_ref() != Some(&reported_identity);
            let dashboard_brightness_dirty = keyboard_brightness_edit.is_dirty();
            if dashboard_brightness_dirty {
                if let (Some(brightness), Some(draft)) = (
                    keyboard_brightness_edit.draft,
                    lighting_draft.borrow_mut().as_mut(),
                ) {
                    draft.brightness = brightness;
                }
            }
            let reported_draft = LightingDraft::from_info(l);
            let should_sync_draft = should_sync_lighting_draft(
                lighting_baseline.borrow().as_ref(),
                lighting_draft.borrow().as_ref(),
                &reported_draft,
                identity_changed,
                dashboard_brightness_dirty,
            );
            if successful_apply {
                last_lighting_apply_success.set(lighting_apply_success_revision);
            }
            lighting_syncing.set(true);
            lighting_overview_group.set_title(&lighting_device_title(l));
            lighting_device.set_text(&lighting_device_label(l));
            lighting_backend.set_text(&lighting_backend_label(l));
            lighting_current.set_text(&lighting_current_label(l));
            lighting_mode.set_text(&lighting_mode_label(l));
            lighting_rgb_current.set_text(&lighting_rgb_current_label(l));
            lighting_rgb_capability.set_text(if native_rgb_write_blocked(l) {
                "Detected · writes disabled"
            } else if l.supports_rgb {
                "Available"
            } else {
                "Not available"
            });
            lighting_argb_capability.set_text(&lighting_topology_capability_text(l, true));
            lighting_per_key_capability.set_text(&lighting_topology_capability_text(l, false));
            lighting_device_group.set_title(&lighting_device_title(l));
            lighting_device_backend.set_text(&lighting_backend_label(l));
            lighting_device_rgb.set_text(if native_rgb_write_blocked(l) {
                "Detected · writes disabled"
            } else if l.supports_rgb {
                "Supported"
            } else {
                "Not supported"
            });
            lighting_device_effects.set_text(&l.supported_modes.len().to_string());
            lighting_device_control.set_text(lighting_device_control_label(l));
            lighting_preview_group.set_visible(true);
            preview_caption.set_text(&lighting_preview_caption(l));

            brightness_scale.set_range(0.0, l.max_brightness as f64);
            let can_set = l.can_set;
            let native_rgb_blocked = native_rgb_write_blocked(l);
            let effect_controls_writable = lighting_effect_controls_writable(l);
            let capability_title = if native_rgb_blocked {
                lighting_readiness_message(l)
            } else if l.authorization_required {
                "Administrator authorization required when applying".to_string()
            } else if l.authorization == "denied" {
                "Administrator authorization was denied".to_string()
            } else if can_set {
                "Lighting controls are available".to_string()
            } else {
                lighting_readiness_message(l)
            };
            lighting_capability_banner.set_title(&capability_title);
            lighting_capability_banner.set_revealed(
                native_rgb_blocked
                    || !can_set
                    || l.authorization_required
                    || l.authorization == "denied",
            );
            brightness_row.set_visible(l.supports_brightness);
            brightness_scale.set_sensitive(can_set && l.supports_brightness);
            brightness_row.set_subtitle(&lighting_brightness_subtitle(
                Some(l),
                &caps.kbd_backlight_access,
            ));
            mode_row.set_subtitle(&lighting_mode_subtitle(Some(l), &caps.kbd_backlight_access));
            apply_row.set_subtitle(&lighting_apply_subtitle(
                Some(l),
                &caps.kbd_backlight_access,
            ));
            if !can_set {
                brightness_row.set_subtitle("Unavailable · see capability status above");
                mode_row.set_subtitle("Unavailable · see capability status above");
                apply_row.set_subtitle("Unavailable · see capability status above");
            }

            let modes = l.supported_modes.clone();
            mode_row.set_visible(l.supports_modes && !modes.is_empty());
            mode_combo
                .set_sensitive(effect_controls_writable && l.supports_modes && !modes.is_empty());
            if !mode_combo.is_focus() {
                let mut last = last_supported_modes.borrow_mut();
                if *last != modes {
                    mode_combo.remove_all();
                    for m in &modes {
                        mode_combo.append(Some(m), m);
                    }
                    *last = modes.clone();
                }
            }

            let selected_mode = lighting_draft
                .borrow()
                .as_ref()
                .map(|draft| draft.mode.clone())
                .unwrap_or_else(|| l.mode.clone());

            let show_primary_colour =
                l.supports_rgb && lighting_mode_supports_primary_colour(&selected_mode);
            rgb_button.set_sensitive(effect_controls_writable && show_primary_colour);
            rgb_hex_entry.set_sensitive(effect_controls_writable && show_primary_colour);
            rgb_row.set_visible(show_primary_colour);
            quick_colour_row.set_visible(show_primary_colour);
            quick_colour_row.set_sensitive(effect_controls_writable && show_primary_colour);
            secondary_rgb_row.set_visible(
                l.supports_rgb && lighting_mode_supports_secondary_colour(&selected_mode),
            );
            secondary_rgb_button.set_sensitive(effect_controls_writable && l.supports_rgb);
            secondary_rgb_hex_entry.set_sensitive(effect_controls_writable && l.supports_rgb);

            let speeds = l.supported_speeds.clone();
            let show_speed = l.supports_speed
                && !speeds.is_empty()
                && lighting_mode_supports_speed(&selected_mode);
            speed_row.set_visible(show_speed);
            speed_combo.set_sensitive(effect_controls_writable && show_speed);
            if !speed_combo.is_focus() {
                let mut last = last_supported_speeds.borrow_mut();
                if *last != speeds {
                    speed_combo.remove_all();
                    for speed in &speeds {
                        speed_combo.append(Some(speed), speed);
                    }
                    *last = speeds.clone();
                }
                let selected = lighting_draft
                    .borrow()
                    .as_ref()
                    .and_then(|draft| draft.speed.clone())
                    .or_else(|| l.speed.clone());
                select_combo_value(&speed_combo, &speeds, selected.as_deref());
            }

            let directions = l.supported_directions.clone();
            let show_direction =
                !directions.is_empty() && lighting_mode_supports_direction(&selected_mode);
            direction_row.set_visible(show_direction);
            direction_combo.set_sensitive(effect_controls_writable && show_direction);
            if !direction_combo.is_focus() {
                let mut last = last_supported_directions.borrow_mut();
                if *last != directions {
                    direction_combo.remove_all();
                    for direction in &directions {
                        direction_combo.append(Some(direction), direction);
                    }
                    *last = directions.clone();
                }
                let selected = lighting_draft
                    .borrow()
                    .as_ref()
                    .and_then(|draft| draft.direction.clone())
                    .or_else(|| l.direction.clone());
                select_combo_value(&direction_combo, &directions, selected.as_deref());
            }

            let zones = l.supported_zones.clone();
            let show_zones = l.supports_zones && !zones.is_empty();
            zone_row.set_visible(show_zones);
            zone_combo.set_sensitive(effect_controls_writable && show_zones);
            if !zone_combo.is_focus() {
                let mut last = last_supported_zones.borrow_mut();
                if *last != zones {
                    zone_combo.remove_all();
                    for zone in &zones {
                        zone_combo.append(Some(zone), zone);
                    }
                    *last = zones.clone();
                }
                let selected = lighting_draft
                    .borrow()
                    .as_ref()
                    .and_then(|draft| draft.zone.clone())
                    .or_else(|| l.active_zone.clone());
                select_combo_value(&zone_combo, &zones, selected.as_deref());
            }
            let has_visible_controls =
                l.supports_brightness || (l.supports_modes && !modes.is_empty()) || l.supports_rgb;
            lighting_controls_group.set_visible(has_visible_controls);
            apply_row.set_visible(can_set && has_visible_controls);
            if should_sync_draft {
                let value = if dashboard_brightness_dirty {
                    lighting_draft
                        .borrow()
                        .clone()
                        .unwrap_or_else(|| LightingDraft::from_info(l))
                } else {
                    reported_draft
                };
                set_lighting_controls_from_draft(
                    &value,
                    &brightness_scale,
                    &mode_combo,
                    &rgb_button,
                    &secondary_rgb_button,
                    &rgb_hex_entry,
                    &secondary_rgb_hex_entry,
                    &speed_combo,
                    &direction_combo,
                    &zone_combo,
                );
                if !dashboard_brightness_dirty {
                    *lighting_baseline.borrow_mut() = Some(value.clone());
                    *lighting_draft.borrow_mut() = Some(value);
                    *lighting_draft_identity.borrow_mut() = Some(reported_identity);
                }
                lighting_preview.queue_draw();
            }
            let dirty = lighting_draft.borrow().as_ref() != lighting_baseline.borrow().as_ref();
            let valid_hex = (!effect_controls_writable
                || !show_primary_colour
                || rgb_hex_to_rgba(&rgb_hex_entry.text()).is_some())
                && (!effect_controls_writable
                    || !secondary_rgb_row.is_visible()
                    || rgb_hex_to_rgba(&secondary_rgb_hex_entry.text()).is_some());
            let brightness_dirty = lighting_draft
                .borrow()
                .as_ref()
                .zip(lighting_baseline.borrow().as_ref())
                .is_some_and(|(draft, baseline)| draft.brightness != baseline.brightness);
            apply_lighting.set_sensitive(lighting_apply_allowed(
                can_set,
                has_visible_controls,
                dirty,
                valid_hex,
                lighting_apply_in_progress,
                effect_controls_writable,
                brightness_dirty,
            ));
            reset_lighting.set_sensitive(dirty && !lighting_apply_in_progress);
            apply_lighting.set_label(if lighting_apply_in_progress {
                "Applying…"
            } else if successful_apply {
                "Applied"
            } else if lighting_error_txt.is_some() {
                "Failed · Retry"
            } else if l.authorization_required {
                "Unlock & Apply"
            } else {
                "Apply to Keyboard"
            });
            lighting_current_summary
                .set_text(&lighting_draft_summary(lighting_baseline.borrow().as_ref()));
            let pending_summary = if dirty {
                lighting_draft_summary(lighting_draft.borrow().as_ref())
            } else {
                "No pending changes".to_string()
            };
            lighting_pending_summary.set_text(&pending_summary);
            if native_rgb_blocked {
                lighting_rgb_note.set_text(
                    "Native RGB control is unavailable pending physical hardware validation.",
                );
            } else if !l.supports_rgb {
                lighting_rgb_note
                    .set_text("RGB effects are not exposed by the current lighting backend.");
            }
            lighting_rgb_note.set_visible(!l.supports_rgb || native_rgb_blocked);
            rgb_row.set_subtitle(&lighting_rgb_subtitle(Some(l), &caps.kbd_backlight_access));
            let apply_subtitle = if lighting_apply_in_progress {
                "Sending the staged command through the keyboard backend.".to_string()
            } else if successful_apply {
                "Command accepted by keyboard backend.".to_string()
            } else if let Some(error) = lighting_error_txt.as_deref() {
                friendly_lighting_error(error)
            } else {
                lighting_apply_subtitle(Some(l), &caps.kbd_backlight_access)
            };
            apply_row.set_subtitle(&apply_subtitle);
            lighting_syncing.set(false);
        } else {
            lighting_overview_group.set_title("Lighting Device");
            lighting_capability_banner.set_title(&format!(
                "Lighting controls unavailable · {}",
                feature_value_label(&caps.kbd_backlight_access)
            ));
            lighting_capability_banner.set_revealed(true);
            lighting_backend.set_text(&feature_value_label(&caps.kbd_backlight_access));
            lighting_device.set_text(&lighting_placeholder_value(&caps.kbd_backlight_access));
            lighting_current.set_text(&lighting_placeholder_value(&caps.kbd_backlight_access));
            lighting_mode.set_text(&lighting_placeholder_value(&caps.kbd_backlight_access));
            lighting_rgb_current.set_text(&lighting_placeholder_value(&caps.kbd_backlight_access));
            lighting_rgb_capability.set_text("Not available");
            lighting_argb_capability.set_text("Not available");
            lighting_per_key_capability.set_text("Not available");
            lighting_preview_group.set_visible(false);
            lighting_device_group.set_title("ROG Keyboard");
            lighting_device_backend.set_text("Not detected");
            lighting_device_rgb.set_text("Unavailable");
            lighting_device_effects.set_text("0");
            lighting_device_control.set_text("Unavailable");
            lighting_rgb_note
                .set_text("RGB effects are not exposed by the current lighting backend.");
            brightness_scale.set_range(0.0, 3.0);
            if !brightness_scale.is_focus() {
                brightness_scale.set_value(0.0);
            }
            brightness_scale.set_sensitive(false);
            mode_combo.set_sensitive(false);
            apply_lighting.set_sensitive(false);
            reset_lighting.set_sensitive(false);
            rgb_button.set_sensitive(false);
            lighting_controls_group.set_visible(false);
            brightness_row.set_visible(false);
            mode_row.set_visible(false);
            apply_row.set_visible(false);
            rgb_row.set_visible(false);
            quick_colour_row.set_visible(false);
            secondary_rgb_row.set_visible(false);
            speed_row.set_visible(false);
            direction_row.set_visible(false);
            zone_row.set_visible(false);
            lighting_rgb_note.set_visible(true);
            brightness_row.set_subtitle(&lighting_brightness_subtitle(
                None,
                &caps.kbd_backlight_access,
            ));
            mode_row.set_subtitle(&lighting_mode_subtitle(None, &caps.kbd_backlight_access));
            apply_row.set_subtitle(&lighting_apply_subtitle(None, &caps.kbd_backlight_access));
            rgb_row.set_subtitle(&lighting_rgb_subtitle(None, &caps.kbd_backlight_access));
            brightness_row.set_subtitle("Unavailable · see capability status above");
            mode_row.set_subtitle("Unavailable · see capability status above");
            apply_row.set_subtitle("Unavailable · see capability status above");
            if !mode_combo.is_focus() {
                mode_combo.remove_all();
                last_supported_modes.borrow_mut().clear();
            }
            speed_combo.remove_all();
            direction_combo.remove_all();
            zone_combo.remove_all();
            last_supported_speeds.borrow_mut().clear();
            last_supported_directions.borrow_mut().clear();
            last_supported_zones.borrow_mut().clear();
        }

        if let Some(msg) = lighting_error_txt {
            lighting_last_action.set_text(&friendly_action_error(&msg));
        } else {
            lighting_last_action.set_text(&lighting_last_action_text(
                lighting.as_ref(),
                &caps.kbd_backlight_access,
            ));
        }

        about_latest_release.set_text(
            update_state
                .latest_version
                .as_deref()
                .unwrap_or("Waiting for a manual check."),
        );
        about_update_status.set_text(&update_state.status_text);
        about_last_check.set_text(
            &update_state
                .last_checked_unix
                .map(format_timestamp_local)
                .unwrap_or_else(|| "Not checked in this session.".to_string()),
        );
        about_last_result.set_text(&update_state.last_result_text);
        about_release_notes.set_text(
            update_state
                .release_notes_preview
                .as_deref()
                .unwrap_or("Release notes from the latest checked release will appear here."),
        );
        if let Some(full_notes) = update_state.release_notes_full.as_deref() {
            release_notes_full.set_text(full_notes);
            release_notes_expander.set_visible(true);
        } else {
            release_notes_full.set_text("");
            release_notes_expander.set_visible(false);
        }

        let check_subtitle = if update_check_in_progress {
            "Checking the latest GitHub release right now."
        } else {
            "Query the latest GitHub release without blocking the UI."
        };
        check_updates_row.set_subtitle(check_subtitle);
        check_updates_button.set_sensitive(update_check_available && !update_check_in_progress);

        update_action_button.set_label(&update_state.update_action_label);
        update_action_row.set_subtitle(&update_state.update_action_subtitle);
        update_action_button
            .set_sensitive(!update_check_in_progress && update_state.release_page_url.is_some());

        glib::ControlFlow::Continue
    });
}

fn spawn_background(shared: Arc<Mutex<SharedUiState>>, app_metadata: AppMetadata) {
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Runtime::new() {
            Ok(rt) => rt,
            Err(e) => {
                if let Ok(mut st) = shared.lock() {
                    st.daemon_error = Some(format!("failed to start tokio runtime: {e}"));
                    st.mark_render_dirty();
                }
                return;
            }
        };

        rt.block_on(async move {
            let tray = RogTray {
                shared: shared.clone(),
                summary: "rog-helper".to_string(),
            };

            let tray_handle = match tray.assume_sni_available(true).spawn().await {
                Ok(handle) => {
                    apply_tray_availability(&shared, TrayAvailability::RegistrationPending);
                    Some(handle)
                }
                Err(e) => {
                    warn!("tray unavailable: {e}");
                    apply_tray_availability(&shared, TrayAvailability::RegistrationFailed);
                    None
                }
            };
            let publish_shared = shared.clone();
            let item_name_prefix = format!("org.kde.StatusNotifierItem-{}-", std::process::id());
            tokio::spawn(async move {
                let failed_shared = publish_shared.clone();
                if let Err(error) = tray_lifecycle::monitor(item_name_prefix, move |availability| {
                    apply_tray_availability(&publish_shared, availability);
                })
                .await
                {
                    warn!("failed to monitor StatusNotifierWatcher: {error}");
                    apply_tray_availability(&failed_shared, TrayAvailability::RegistrationFailed);
                }
            });

            match fetch_configuration().await {
                Ok(config) => {
                    if let Err(error) = sync_autostart(&config.ui) {
                        warn!("failed to synchronize autostart state: {error}");
                    }
                    if let Ok(mut st) = shared.lock() {
                        if st.pending_config_save.is_none() && !st.pending_config_reset {
                            st.settings = config;
                            if st.selected_saved_profile_id.is_none() {
                                st.selected_saved_profile_id =
                                    st.settings.profiles.first().map(|profile| profile.id.clone());
                                st.saved_profile_draft = st.settings.profiles.first().cloned();
                            }
                            st.mark_render_dirty();
                        }
                    }
                }
                Err(error) => warn!("unable to read daemon configuration: {error}"),
            }

            loop {
                if shared.lock().map(|st| st.quit).unwrap_or(true) {
                    break;
                }

                let pending_config_reset = shared
                    .lock()
                    .ok()
                    .map(|mut st| std::mem::take(&mut st.pending_config_reset))
                    .unwrap_or(false);
                if pending_config_reset {
                    match reset_configuration().await {
                        Ok(config) => {
                            if let Err(error) = sync_autostart(&config.ui) {
                                warn!("failed to reset autostart state: {error}");
                            }
                            if let Ok(mut st) = shared.lock() {
                                st.settings = config;
                                st.pending_config_save = None;
                                st.selected_saved_profile_id = None;
                                st.saved_profile_draft = None;
                                st.saved_profile_charge_limit_value = 80;
                                st.saved_profile_creation_draft =
                                    SavedProfileCreationDraft::default();
                                st.pending_toast =
                                    Some(("Settings reset to defaults.".to_string(), false));
                                st.mark_render_dirty();
                            }
                        }
                        Err(error) => {
                            if let Ok(mut st) = shared.lock() {
                                st.pending_toast = Some((error, true));
                            }
                        }
                    }
                }

                let pending_config = shared
                    .lock()
                    .ok()
                    .and_then(|mut st| st.pending_config_save.take());
                if let Some(config) = pending_config {
                    if let Err(error) = save_configuration(&config).await {
                        let persisted = fetch_configuration().await.ok();
                        if let Some(config) = persisted.as_ref() {
                            let _ = sync_autostart(&config.ui);
                        }
                        if let Ok(mut st) = shared.lock() {
                            if let Some(config) = persisted {
                                st.settings = config;
                            }
                            st.pending_toast = Some((error, true));
                            st.mark_render_dirty();
                        }
                    }
                }

                let resume_automation_requested = shared
                    .lock()
                    .ok()
                    .map(|mut state| std::mem::take(&mut state.pending_resume_automation))
                    .unwrap_or(false);
                if resume_automation_requested {
                    match resume_automation().await {
                        Ok(()) => {
                            if let Ok(mut state) = shared.lock() {
                                state.pending_toast = Some((
                                    "Automation resumed. The daemon will evaluate the current power rule.".into(),
                                    false,
                                ));
                            }
                        }
                        Err(error) => {
                            if let Ok(mut state) = shared.lock() {
                                state.pending_toast = Some((error, true));
                            }
                        }
                    }
                }

                let pending_display_refresh = shared
                    .lock()
                    .ok()
                    .map(|mut state| std::mem::take(&mut state.pending_display_refresh))
                    .unwrap_or(false);
                if pending_display_refresh {
                    let snapshot = tokio::task::spawn_blocking(display::discover)
                        .await
                        .unwrap_or_else(|error| display::DisplaySnapshot {
                            session_type: "unknown".into(),
                            backend: "unavailable".into(),
                            internal_output: None,
                            current_mode: None,
                            current_rate: None,
                            supported_rates: Vec::new(),
                            reason: format!("Display discovery worker failed: {error}"),
                        });
                    if let Ok(mut state) = shared.lock() {
                        state.display_draft_rate = snapshot.current_rate;
                        state.display_snapshot = snapshot;
                        state.mark_render_dirty();
                    }
                }

                let pending_display_apply = shared
                    .lock()
                    .ok()
                    .and_then(|mut state| state.pending_display_apply.take());
                if let Some(rate) = pending_display_apply {
                    if let Ok(mut state) = shared.lock() {
                        state.display_action_in_progress = true;
                        state.mark_render_dirty();
                    }
                    let result = tokio::task::spawn_blocking(move || display::apply_refresh_rate(rate))
                        .await
                        .unwrap_or_else(|error| Err(format!("Display operation worker failed: {error}")));
                    complete_display_apply(shared.clone(), result, display::discover).await;
                }

                let pending_saved_profile_action = shared
                    .lock()
                    .ok()
                    .and_then(|mut st| st.pending_saved_profile_action.take());
                if let Some(action) = pending_saved_profile_action {
                    let reset_creation_draft = matches!(
                        &action,
                        PendingSavedProfileAction::Create {
                            reset_creation_draft: true,
                            ..
                        }
                    );
                    let result = submit_saved_profile_action(action).await;
                    if let Ok(mut st) = shared.lock() {
                        st.saved_profile_action_in_progress = false;
                        match result {
                            Ok(SavedProfileActionResult::Saved(profile)) => {
                                let profile = *profile;
                                if let Some(existing) = st
                                    .settings
                                    .profiles
                                    .iter_mut()
                                    .find(|existing| existing.id == profile.id)
                                {
                                    *existing = profile.clone();
                                } else {
                                    st.settings.profiles.push(profile.clone());
                                }
                                st.selected_saved_profile_id = Some(profile.id.clone());
                                st.saved_profile_charge_limit_value = profile
                                    .settings
                                    .battery_charge_limit
                                    .unwrap_or(80);
                                st.saved_profile_draft = Some(profile);
                                if reset_creation_draft {
                                    st.saved_profile_creation_draft =
                                        SavedProfileCreationDraft::default();
                                }
                                st.pending_toast = Some(("Saved profile updated. Hardware was not changed.".into(), false));
                                let profiles = st.settings.profiles.clone();
                                if let Some(pending) = st.pending_config_save.as_mut() {
                                    pending.profiles = profiles;
                                }
                            }
                            Ok(SavedProfileActionResult::Deleted(id)) => {
                                st.settings.profiles.retain(|profile| profile.id != id);
                                if st.settings.controls.preferred_profile_id.as_deref() == Some(&id) {
                                    st.settings.controls.preferred_profile_id = None;
                                }
                                st.selected_saved_profile_id = st.settings.profiles.first().map(|profile| profile.id.clone());
                                st.saved_profile_draft = st.settings.profiles.first().cloned();
                                st.saved_profile_charge_limit_value = st
                                    .saved_profile_draft
                                    .as_ref()
                                    .and_then(|profile| profile.settings.battery_charge_limit)
                                    .unwrap_or(80);
                                st.pending_toast = Some(("Saved profile deleted. Hardware was not changed.".into(), false));
                                let profiles = st.settings.profiles.clone();
                                if let Some(pending) = st.pending_config_save.as_mut() {
                                    pending.profiles = profiles;
                                }
                            }
                            Err(error) => st.pending_toast = Some((error, true)),
                        }
                        st.mark_render_dirty();
                    }
                }

                let pending_profile = shared
                    .lock()
                    .ok()
                    .and_then(|mut st| st.pending_profile.take());
                if let Some(profile) = pending_profile {
                    if let Err(e) = apply_profile(profile).await {
                        if let Ok(mut st) = shared.lock() {
                            st.profile_edit.apply_failed();
                            st.action_error = Some(e);
                        }
                    }
                }

                let pending_gpu_mode = shared
                    .lock()
                    .ok()
                    .and_then(|mut st| st.pending_gpu_mode.take());
                if let Some(mode) = pending_gpu_mode {
                    match apply_gpu_mode(mode).await {
                        Ok(()) => {
                            if let Ok(mut st) = shared.lock() {
                                st.action_error = None;
                            }
                        }
                        Err(e) => {
                            if let Ok(mut st) = shared.lock() {
                                st.gpu_mode_edit.apply_failed();
                                st.action_error = Some(e);
                            }
                        }
                    }
                }

                let pending_battery_limit = shared
                    .lock()
                    .ok()
                    .and_then(|mut st| st.pending_battery_limit.take());
                if let Some(limit) = pending_battery_limit {
                    match apply_battery_limit(limit).await {
                        Ok(()) => {
                            // Keep the draft until a later daemon poll reports this exact value.
                        }
                        Err(e) => {
                            if let Ok(mut st) = shared.lock() {
                                st.battery_limit_edit.apply_failed();
                                st.action_error = Some(e);
                                st.mark_render_dirty();
                            }
                        }
                    }
                }

                let pending_cpu_actions = shared
                    .lock()
                    .ok()
                    .map(|mut st| std::mem::take(&mut st.pending_cpu_actions))
                    .unwrap_or_default();
                if !pending_cpu_actions.is_empty() {
                    match apply_cpu_actions(pending_cpu_actions).await {
                        Ok(()) => {
                            if let Ok(mut st) = shared.lock() {
                                st.action_error = None;
                                st.pending_toast =
                                    Some(("CPU settings applied".to_string(), false));
                            }
                        }
                        Err(e) => {
                            if let Ok(mut st) = shared.lock() {
                                st.cpu_turbo_edit.apply_failed();
                                st.cpu_power_mode_edit.apply_failed();
                                st.cpu_freq_limits_edit.apply_failed();
                                st.cpu_governor_edit.apply_failed();
                                st.cpu_epp_edit.apply_failed();
                                st.action_error = Some(e.clone());
                                st.pending_toast = Some((e, true));
                            }
                        }
                    }
                }

                // Apply pending lighting action before refreshing state.
                let pending = shared
                    .lock()
                    .ok()
                    .and_then(|mut st| st.pending_lighting.take());
                if let Some(p) = pending {
                    match apply_lighting(p).await {
                        Ok(()) => {
                            if let Ok(mut st) = shared.lock() {
                                let lighting_page_apply = st.lighting_apply_in_progress;
                                st.lighting_apply_in_progress = false;
                                if lighting_page_apply {
                                    st.lighting_apply_success_revision =
                                        st.lighting_apply_success_revision.wrapping_add(1);
                                }
                                st.lighting_error = None;
                                st.pending_toast =
                                    Some(("Keyboard lighting updated.".to_string(), false));
                                st.mark_render_dirty();
                            }
                        }
                        Err(e) => {
                            if let Ok(mut st) = shared.lock() {
                                st.lighting_apply_in_progress = false;
                                st.keyboard_brightness_edit.apply_failed();
                                st.lighting_error = Some(e.clone());
                                st.pending_toast =
                                    Some((friendly_lighting_error(&e), true));
                                st.mark_render_dirty();
                            }
                        }
                    }
                }

                let pending_fan_action = shared
                    .lock()
                    .ok()
                    .and_then(|mut st| st.pending_fan_action.take());
                if let Some(action) = pending_fan_action {
                    let curve_request = match &action {
                        PendingFanAction::Curve { fan_id, points } => {
                            Some((fan_id.clone(), points.clone()))
                        }
                        _ => None,
                    };
                    let sync_action = matches!(action, PendingFanAction::Sync(_));
                    let sync_setting = match &action {
                        PendingFanAction::Sync(enabled) => Some(*enabled),
                        _ => None,
                    };
                    match apply_fan_action(action).await {
                        Ok(()) => {
                            let mut success_message = "Fan setting applied".to_string();
                            if let Some(enabled) = sync_setting {
                                if let Err(error) = persist_settings_change(&shared, |settings| {
                                    settings.controls.fan_sync_enabled = enabled;
                                }) {
                                    success_message = format!(
                                        "Fan sync changed, but its preference could not be saved: {error}"
                                    );
                                }
                            }
                            if let Ok(mut st) = shared.lock() {
                                st.action_error = None;
                                st.fan_curve_apply_confirmed = curve_request;
                                st.pending_toast = Some((success_message, false));
                                st.mark_render_dirty();
                            }
                        }
                        Err(e) => {
                            if let Ok(mut st) = shared.lock() {
                                if sync_action {
                                    st.fan_sync_edit.reset();
                                    let reported_sync = st.fan_state.sync_enabled;
                                    st.settings.controls.fan_sync_enabled = reported_sync;
                                    st.pending_config_save = Some(st.settings.clone());
                                }
                                st.action_error = Some(e.clone());
                                st.fan_curve_apply_confirmed = None;
                                st.pending_toast = Some((e, true));
                                st.mark_render_dirty();
                            }
                        }
                    }
                }

                let pending_update_check = shared
                    .lock()
                    .ok()
                    .map(|mut st| std::mem::take(&mut st.pending_update_check))
                    .unwrap_or(false);
                if pending_update_check {
                    match check_for_updates(&app_metadata).await {
                        Ok(update_state) => {
                            if let Ok(mut st) = shared.lock() {
                                st.update_state = update_state;
                                st.update_check_in_progress = false;
                                st.mark_render_dirty();
                            }
                        }
                        Err(error) => {
                            if let Ok(mut st) = shared.lock() {
                                st.update_state = update_check_failed_state(&app_metadata, &error);
                                st.update_check_in_progress = false;
                                st.pending_toast =
                                    Some(("Unable to check for updates right now.".to_string(), true));
                                st.mark_render_dirty();
                            }
                        }
                    }
                }

                let pending_daemon_restart = shared
                    .lock()
                    .ok()
                    .map(|mut state| std::mem::take(&mut state.pending_daemon_restart))
                    .unwrap_or(false);
                if pending_daemon_restart {
                    match restart_current_user_daemon().await {
                        Ok(()) => {
                            tokio::time::sleep(Duration::from_millis(500)).await;
                            if let Ok(mut state) = shared.lock() {
                                state.daemon_restart_in_progress = false;
                                state.daemon_identity = DaemonIdentity::checking();
                                state.pending_setup_refresh = true;
                                state.pending_toast = Some((
                                    "Session service restarted for this user.".to_string(),
                                    false,
                                ));
                                state.mark_render_dirty();
                            }
                        }
                        Err(error) => {
                            if let Ok(mut state) = shared.lock() {
                                state.daemon_restart_in_progress = false;
                                state.pending_toast = Some((error, true));
                                state.mark_render_dirty();
                            }
                        }
                    }
                }

                match fetch_state().await {
                    Ok((
                        t,
                        cpu,
                        cpu_caps,
                        caps,
                        caps_text,
                        warnings,
                        profile,
                        gpu_mode,
                        battery_limit,
                        lighting,
                        fan_state,
                        automation_status,
                    )) => {
                        let summary = summary_from_state(&t, profile.as_deref(), gpu_mode.as_deref());
                        if let Some(h) = &tray_handle {
                            let _ = h.update(|tray| tray.summary = summary.clone()).await;
                        }
                        if let Ok(mut st) = shared.lock() {
                            let gpu_temp_c = t.gpu_temp_c;
                            let gpu_usage_percent = t.gpu_usage_percent;
                            let memory_used_percent = t.mem_used_percent;
                            st.telemetry = Some(t);
                            st.cpu = cpu.clone();
                            st.cpu_caps = cpu_caps;
                            push_history(
                                &mut st.cpu_usage_history,
                                cpu.as_ref().and_then(|c| c.usage_percent),
                                60,
                            );
                            push_history(
                                &mut st.cpu_temp_history,
                                cpu.as_ref().and_then(|c| c.temp_c),
                                60,
                            );
                            push_history(
                                &mut st.cpu_power_history,
                                cpu.as_ref().and_then(|c| c.package_power_w),
                                60,
                            );
                            push_history(&mut st.gpu_temp_history, gpu_temp_c, 60);
                            push_history(&mut st.gpu_usage_history, gpu_usage_percent, 60);
                            push_history(
                                &mut st.memory_usage_history,
                                memory_used_percent,
                                60,
                            );
                            st.caps = caps;
                            st.caps_text = caps_text;
                            st.warnings = warnings;
                            st.profile = profile.clone();
                            st.gpu_mode = gpu_mode.clone();
                            st.profile_edit.update_reported(profile);
                            st.gpu_mode_edit.update_reported(gpu_mode);
                            st.battery_limit = battery_limit;
                            st.battery_limit_edit.update_reported(battery_limit);
                            st.keyboard_brightness_edit.update_reported(
                                lighting
                                    .as_ref()
                                    .filter(|info| info.supports_brightness)
                                    .map(|info| info.brightness),
                            );
                            st.cpu_turbo_edit.update_reported(
                                cpu.as_ref().and_then(|data| data.turbo_boost_enabled),
                            );
                            st.cpu_power_mode_edit.update_reported(
                                cpu.as_ref().map(|data| cpu_power_preset_from_epp(data.epp.as_deref())),
                            );
                            st.cpu_freq_limits_edit.update_reported(cpu.as_ref().map(|data| {
                                (data.min_freq_mhz, data.max_freq_mhz)
                            }));
                            st.cpu_governor_edit.update_reported(
                                cpu.as_ref().and_then(|data| data.governor.clone()),
                            );
                            st.cpu_epp_edit.update_reported(
                                cpu.as_ref().and_then(|data| data.epp.clone()),
                            );
                            st.lighting = lighting;
                            st.fan_sync_edit
                                .update_reported(Some(fan_state.sync_enabled));
                            st.fan_state = fan_state;
                            st.automation_status = automation_status;
                            st.daemon_error = None;
                            st.mark_render_dirty();
                        }
                    }
                    Err(e) => {
                        warn!("{e}");
                        if let Ok(mut st) = shared.lock() {
                            push_history(&mut st.cpu_usage_history, None, 60);
                            push_history(&mut st.cpu_temp_history, None, 60);
                            push_history(&mut st.cpu_power_history, None, 60);
                            push_history(&mut st.gpu_temp_history, None, 60);
                            push_history(&mut st.gpu_usage_history, None, 60);
                            push_history(&mut st.memory_usage_history, None, 60);
                            st.setup_status = SetupStatus::daemon_unavailable(e.clone());
                            st.daemon_error = Some(e);
                            st.mark_render_dirty();
                        }
                    }
                }

                let storage = tokio::time::timeout(Duration::from_secs(2), fetch_storage_state()).await;
                if let Ok(mut state) = shared.lock() {
                    state.storage = Some(match storage {
                        Ok(Ok(storage)) => storage,
                        _ => StorageSnapshot {
                            status: "Storage monitoring unavailable. Update or restart rog-helperd.".into(),
                            ..StorageSnapshot::default()
                        },
                    });
                    state.mark_render_dirty();
                }
                let diagnostics_requested = shared
                    .lock()
                    .ok()
                    .map(|mut state| std::mem::take(&mut state.pending_storage_diagnostics))
                    .unwrap_or(false);
                if diagnostics_requested {
                    let diagnostics = tokio::time::timeout(
                        Duration::from_secs(5),
                        fetch_storage_diagnostics(),
                    )
                    .await;
                    if let Ok(mut state) = shared.lock() {
                        state.storage_diagnostics = diagnostics.ok().and_then(Result::ok);
                        state.mark_render_dirty();
                    }
                }

                let refresh_setup = shared
                    .lock()
                    .ok()
                    .map(|mut state| std::mem::take(&mut state.pending_setup_refresh))
                    .unwrap_or(false);
                if refresh_setup {
                    if let Ok(mut state) = shared.lock() {
                        state.setup_refreshing = true;
                        state.mark_render_dirty();
                    }
                    let (setup_result, privileged_result, identity_result, assistant_result) = tokio::join!(
                        fetch_setup_status(),
                        fetch_privileged_status(),
                        fetch_daemon_identity(),
                        fetch_setup_assistant_report()
                    );
                    if let Ok(mut state) = shared.lock() {
                        state.setup_assistant_report = assistant_result.unwrap_or_else(|error|
                            format!("Setup plan unavailable: {error}. Recheck services after updating the session daemon."));
                        state.privileged_status = Some(privileged_result.unwrap_or_else(|_| {
                            PrivilegedStatus::unavailable(false, false)
                        }));
                        state.daemon_identity = match identity_result {
                            Ok(identity) => identity,
                            Err(ref error)
                                if setup_result.is_ok() || state.daemon_error.is_none() =>
                            {
                                DaemonIdentity::legacy(error)
                            }
                            Err(ref error) => DaemonIdentity::unreachable(error),
                        };
                    }
                    match setup_result {
                        Ok(status) => {
                            if let Ok(mut state) = shared.lock() {
                                state.setup_status = status;
                                state.setup_refreshing = false;
                                state.pending_toast = Some((
                                    "Setup and access checks refreshed.".to_string(),
                                    false,
                                ));
                                state.mark_render_dirty();
                            }
                        }
                        Err(error) => {
                            if let Ok(mut state) = shared.lock() {
                                state.setup_status = SetupStatus::daemon_unavailable(error.clone());
                                state.setup_refreshing = false;
                                state.pending_toast = Some((
                                    "Setup checks could not reach rog-helperd.".to_string(),
                                    true,
                                ));
                                state.mark_render_dirty();
                            }
                        }
                    }
                }

                tokio::time::sleep(Duration::from_secs(1)).await;
            }

            if let Some(h) = tray_handle {
                h.shutdown().await;
            }
        });
    });
}

async fn restart_current_user_daemon() -> Result<(), String> {
    tokio::task::spawn_blocking(terminate_legacy_current_user_daemons)
        .await
        .map_err(|error| {
            format!("Unable to inspect the current user's session service: {error}")
        })??;

    let status = tokio::task::spawn_blocking(|| current_user_daemon_restart_command().status())
        .await
        .map_err(|error| format!("Unable to run the current-user service restart: {error}"))?
        .map_err(|error| format!("Unable to start systemctl for this user: {error}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "The current-user service restart failed with {status}. No administrator command was attempted."
        ))
    }
}

fn terminate_legacy_current_user_daemons() -> Result<(), String> {
    let current_uid = fs::metadata("/proc/self")
        .map_err(|error| format!("Unable to identify the current user: {error}"))?
        .uid();
    let mut pids = Vec::new();
    let processes = fs::read_dir("/proc")
        .map_err(|error| format!("Unable to inspect running processes: {error}"))?;

    for entry in processes.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == std::process::id()
            || entry.metadata().map(|metadata| metadata.uid()).ok() != Some(current_uid)
        {
            continue;
        }
        let comm_matches = fs::read_to_string(entry.path().join("comm"))
            .is_ok_and(|comm| comm.trim() == "rog-helperd");
        let executable_matches = fs::read_link(entry.path().join("exe"))
            .ok()
            .as_deref()
            .is_some_and(is_rog_helper_daemon_executable);
        if comm_matches && executable_matches {
            pids.push(pid);
        }
    }

    let Some(mut command) = current_user_daemon_terminate_command(&pids) else {
        return Ok(());
    };
    let status = command
        .status()
        .map_err(|error| format!("Unable to terminate the old session service: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "The old current-user session service could not be stopped ({status})."
        ))
    }
}

fn is_rog_helper_daemon_executable(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "rog-helperd" || name == "rog-helperd (deleted)")
}

fn current_user_daemon_terminate_command(pids: &[u32]) -> Option<Command> {
    if pids.is_empty() {
        return None;
    }
    let mut command = Command::new("/bin/kill");
    command.arg("-TERM");
    command.args(pids.iter().map(u32::to_string));
    Some(command)
}

fn current_user_daemon_restart_command() -> Command {
    let mut command = Command::new("systemctl");
    command.args([
        "--user",
        "--no-ask-password",
        "restart",
        "rog-helperd.service",
    ]);
    command
}

async fn fetch_daemon_identity() -> Result<DaemonIdentity, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session DBus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("failed to connect to daemon proxy: {error}"))?;
    let map = proxy
        .get_daemon_info()
        .await
        .map_err(|error| format!("daemon GetDaemonInfo failed: {error}"))?;
    Ok(daemon_identity_from_dbus(
        &map,
        env!("CARGO_PKG_VERSION"),
        env!("ROG_HELPER_BUILD_ID"),
    ))
}

async fn fetch_setup_assistant_report() -> Result<String, String> {
    tokio::time::timeout(Duration::from_secs(12), async {
        let conn = zbus::Connection::session()
            .await
            .map_err(|e| e.to_string())?;
        let proxy = Daemon1Proxy::new(&conn).await.map_err(|e| e.to_string())?;
        let encoded = proxy
            .get_setup_assistant_snapshot()
            .await
            .map_err(|e| e.to_string())?;
        let snapshot: rog_core::SetupSnapshot =
            toml::from_str(&encoded).map_err(|e| e.to_string())?;
        Ok::<_, String>(rog_providers::setup_assistant::format_setup_report(
            &snapshot.system,
            &snapshot.plan,
        ))
    })
    .await
    .map_err(|_| "Setup discovery timed out".to_string())?
}

async fn fetch_setup_status() -> Result<SetupStatus, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session DBus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("failed to connect to daemon proxy: {error}"))?;
    let map = proxy
        .get_setup_status()
        .await
        .map_err(|error| format!("daemon GetSetupStatus failed: {error}"))?;
    Ok(setup_status_from_dbus(&map))
}

async fn fetch_privileged_status() -> Result<PrivilegedStatus, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session DBus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("failed to connect to daemon proxy: {error}"))?;
    let map = proxy
        .get_privileged_status()
        .await
        .map_err(|error| format!("daemon GetPrivilegedStatus failed: {error}"))?;
    Ok(privileged_status_from_dbus(&map))
}

async fn save_configuration(config: &AppConfig) -> Result<(), String> {
    let contents = config_to_toml(config)?;
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session DBus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("failed to connect to daemon proxy: {error}"))?;
    proxy
        .set_configuration(&contents)
        .await
        .map_err(|error| format!("Unable to save settings through rog-helperd: {error}"))
}

async fn resume_automation() -> Result<(), String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session DBus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("failed to connect to daemon proxy: {error}"))?;
    proxy
        .resume_automation()
        .await
        .map_err(|error| format!("Unable to resume automation through rog-helperd: {error}"))
}

async fn fetch_configuration() -> Result<AppConfig, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session DBus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("failed to connect to daemon proxy: {error}"))?;
    let contents = proxy
        .get_configuration()
        .await
        .map_err(|error| format!("daemon GetConfiguration failed: {error}"))?;
    let loaded = parse_config(&contents);
    for warning in loaded.warnings {
        warn!("daemon configuration warning: {warning}");
    }
    Ok(loaded.config)
}

async fn reset_configuration() -> Result<AppConfig, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session DBus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("failed to connect to daemon proxy: {error}"))?;
    let contents = proxy
        .reset_configuration()
        .await
        .map_err(|error| format!("Unable to reset settings through rog-helperd: {error}"))?;
    Ok(parse_config(&contents).config)
}

async fn submit_saved_profile_action(
    action: PendingSavedProfileAction,
) -> Result<SavedProfileActionResult, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session DBus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("failed to connect to daemon proxy: {error}"))?;
    match action {
        PendingSavedProfileAction::Create { name, settings, .. } => {
            let settings_toml = profile_settings_to_toml(&settings)?;
            let id = proxy
                .create_profile(&name, &settings_toml)
                .await
                .map_err(|error| format!("Unable to create saved profile: {error}"))?;
            Ok(SavedProfileActionResult::Saved(Box::new(NamedProfile {
                schema_version: rog_core::PROFILE_SCHEMA_VERSION,
                id,
                name,
                settings,
                future_fields: Default::default(),
            })))
        }
        PendingSavedProfileAction::Update(profile) => {
            let contents = profile_to_toml(&profile)?;
            proxy
                .update_profile(&profile.id, &contents)
                .await
                .map_err(|error| format!("Unable to save profile changes: {error}"))?;
            Ok(SavedProfileActionResult::Saved(Box::new(profile)))
        }
        PendingSavedProfileAction::Delete(id) => {
            proxy
                .delete_profile(&id)
                .await
                .map_err(|error| format!("Unable to delete saved profile: {error}"))?;
            Ok(SavedProfileActionResult::Deleted(id))
        }
    }
}

enum SavedProfileActionResult {
    Saved(Box<NamedProfile>),
    Deleted(String),
}

async fn fetch_state() -> Result<
    (
        TelemetrySnapshot,
        Option<CpuTelemetry>,
        CpuCaps,
        DeviceCaps,
        String,
        Vec<String>,
        Option<String>,
        Option<String>,
        Option<u8>,
        Option<LightingInfo>,
        FanState,
        AutomationUiStatus,
    ),
    String,
> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("session DBus unavailable: {e}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|e| format!("failed to connect to daemon proxy: {e}"))?;
    let state = proxy
        .get_state()
        .await
        .map_err(|e| format!("daemon GetState failed: {e}"))?;

    let caps_map = dbus_decode::nested_map(&state, dbus_keys::state::CAPS).unwrap_or_default();
    let telemetry_map =
        dbus_decode::nested_map(&state, dbus_keys::state::TELEMETRY).unwrap_or_default();
    let cpu_map = dbus_decode::nested_map(&state, dbus_keys::state::CPU).unwrap_or_default();
    let cpu_caps_map =
        dbus_decode::nested_map(&state, dbus_keys::state::CPU_CAPS).unwrap_or_default();
    let warnings = dbus_decode::strings(&state, dbus_keys::state::WARNINGS).unwrap_or_default();
    let automation_map =
        dbus_decode::nested_map(&state, dbus_keys::state::AUTOMATION).unwrap_or_default();
    let automation_status = automation_status_from_dbus(&automation_map);
    let profile = dbus_decode::string(&state, dbus_keys::state::PROFILE);
    let gpu_mode = dbus_decode::string(&state, dbus_keys::state::GPU_MODE);
    let battery_limit = dbus_decode::unsigned(&state, dbus_keys::state::BATTERY_LIMIT)
        .and_then(|v| u8::try_from(v).ok());
    let lighting =
        dbus_decode::nested_map(&state, dbus_keys::state::LIGHTING).and_then(lighting_from_dbus);
    let fan_state = state
        .get(dbus_keys::FAN_STATE_KEY)
        .cloned()
        .and_then(|v| HashMap::<String, OwnedValue>::try_from(v).ok())
        .map(fan_state_from_dbus)
        .unwrap_or_else(|| {
            FanState::from_fans(
                telemetry_from_dbus(telemetry_map.clone())
                    .fan_rows
                    .iter()
                    .enumerate()
                    .map(|(idx, fan)| FanInfo::read_only_from_telemetry((idx + 1) as u32, fan))
                    .collect(),
            )
        });
    let lighting_diagnostics_details =
        dbus_decode::string(&state, dbus_keys::state::LIGHTING_DIAGNOSTICS_DETAILS);

    let caps = caps_from_dbus(&caps_map);
    let cpu_caps = cpu_caps_from_dbus(&cpu_caps_map);
    let cpu = if cpu_map.is_empty() {
        None
    } else {
        Some(cpu_telemetry_from_dbus(cpu_map))
    };
    let telemetry = telemetry_from_dbus(telemetry_map);
    let mut caps_text = troubleshooting_summary_text(&caps, &cpu_caps, &warnings);
    caps_text.push_str("\n\n");
    caps_text.push_str(&caps_text_from_dbus(caps_map));
    let fan_text = fan_diagnostics_text(&telemetry);
    if !fan_text.is_empty() {
        caps_text.push_str("\n\n");
        caps_text.push_str(&fan_text);
    }
    if let Some(lighting) = lighting.as_ref() {
        caps_text.push_str("\n\n");
        caps_text.push_str(&lighting_diagnostics_text(lighting));
    } else if let Some(details) = lighting_diagnostics_details.as_deref() {
        caps_text.push_str("\n\n");
        caps_text.push_str(details);
    }
    let cpu_access_text = cpu_access_report_text(&cpu_caps);
    if !cpu_access_text.is_empty() {
        caps_text.push_str("\n\n");
        caps_text.push_str(&cpu_access_text);
    }
    if !warnings.is_empty() {
        caps_text.push_str("\n\nWarnings:");
        for w in &warnings {
            caps_text.push_str(&format!("\n  {w}"));
        }
    }

    Ok((
        telemetry,
        cpu,
        cpu_caps,
        caps,
        caps_text,
        warnings,
        profile,
        gpu_mode,
        battery_limit,
        lighting,
        fan_state,
        automation_status,
    ))
}

async fn fetch_storage_state() -> Result<StorageSnapshot, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session D-Bus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("storage daemon proxy unavailable: {error}"))?;
    proxy
        .get_storage_state()
        .await
        .map(storage_ui::decode)
        .map_err(|error| format!("daemon GetStorageState failed: {error}"))
}

async fn fetch_storage_diagnostics() -> Result<StorageSnapshot, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session D-Bus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("storage daemon proxy unavailable: {error}"))?;
    proxy
        .get_storage_diagnostics()
        .await
        .map(storage_ui::decode)
        .map_err(|error| format!("daemon GetStorageDiagnostics failed: {error}"))
}

async fn fetch_storage_plan(
    request: &rog_core::StorageOperationRequest,
) -> Result<rog_core::StorageOperationPlan, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session D-Bus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("storage daemon proxy unavailable: {error}"))?;
    let json = serde_json::to_string(request).map_err(|error| error.to_string())?;
    let response = proxy
        .plan_storage_operation(&json)
        .await
        .map_err(|error| format!("daemon PlanStorageOperation failed: {error}"))?;
    serde_json::from_str(&response).map_err(|error| format!("invalid storage plan: {error}"))
}

async fn execute_storage_operation(
    request: &rog_core::StorageOperationRequest,
) -> Result<rog_core::StorageExecutionResult, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|error| format!("session D-Bus unavailable: {error}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|error| format!("storage daemon proxy unavailable: {error}"))?;
    let json = serde_json::to_string(&rog_core::StorageExecutionRequest {
        target: request.clone(),
    })
    .map_err(|error| error.to_string())?;
    let response = proxy
        .execute_storage_operation(&json)
        .await
        .map_err(|error| format!("daemon ExecuteStorageOperation failed: {error}"))?;
    serde_json::from_str(&response)
        .map_err(|error| format!("invalid storage execution result: {error}"))
}

async fn apply_lighting(p: PendingLighting) -> Result<(), String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("session DBus unavailable: {e}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|e| format!("failed to connect to daemon proxy: {e}"))?;

    let m = lighting_request_to_dbus(p);
    proxy
        .set_lighting(m)
        .await
        .map_err(|e| format!("daemon SetLighting failed: {e}"))?;
    Ok(())
}

fn lighting_request_to_dbus(p: PendingLighting) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    if let Some(brightness) = p.brightness {
        m.insert(
            dbus_keys::lighting::BRIGHTNESS.to_string(),
            OwnedValue::from(brightness),
        );
    }
    if let Some(mode) = p.mode {
        m.insert(dbus_keys::lighting::MODE.to_string(), ov(mode));
    }
    if let Some(rgb) = p.rgb_hex {
        m.insert(dbus_keys::lighting::RGB_HEX.to_string(), ov(rgb));
    }
    if let Some(rgb) = p.secondary_rgb_hex {
        m.insert(dbus_keys::lighting::SECONDARY_RGB_HEX.to_string(), ov(rgb));
    }
    if let Some(speed) = p.speed {
        m.insert(dbus_keys::lighting::SPEED.to_string(), ov(speed));
    }
    if let Some(direction) = p.direction {
        m.insert(dbus_keys::lighting::DIRECTION.to_string(), ov(direction));
    }
    if let Some(zone) = p.zone {
        m.insert("zone".to_string(), ov(zone));
    }
    m
}

async fn apply_fan_action(action: PendingFanAction) -> Result<(), String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("session DBus unavailable: {e}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|e| format!("failed to connect to daemon proxy: {e}"))?;

    match action {
        PendingFanAction::Auto { fan_id } => proxy
            .set_fan_auto(&fan_id)
            .await
            .map_err(|e| format!("daemon SetFanAuto failed: {e}"))?,
        PendingFanAction::ManualPercent { fan_id, percent } => proxy
            .set_fan_manual_percent(&fan_id, percent as u64)
            .await
            .map_err(|e| format!("daemon SetFanManualPercent failed: {e}"))?,
        PendingFanAction::Boost {
            fan_id,
            duration_seconds,
        } => proxy
            .set_fan_boost(&fan_id, 100, duration_seconds)
            .await
            .map_err(|e| format!("daemon SetFanBoost failed: {e}"))?,
        PendingFanAction::Curve { fan_id, points } => {
            let rows = points
                .into_iter()
                .map(|(temp_c, duty_percent)| {
                    let mut row = HashMap::new();
                    row.insert(
                        dbus_keys::fan_curves::TEMP_C.to_string(),
                        OwnedValue::from(u64::from(temp_c)),
                    );
                    row.insert(
                        dbus_keys::fan_curves::SPEED_PERCENT.to_string(),
                        OwnedValue::from(u64::from(duty_percent)),
                    );
                    row
                })
                .collect::<Vec<_>>();
            let mut curve = HashMap::new();
            curve.insert(dbus_keys::fan_curves::POINTS.to_string(), ov(rows));
            proxy
                .set_fan_curve(&fan_id, curve)
                .await
                .map_err(|e| format!("daemon SetFanCurve failed: {e}"))?;
        }
        PendingFanAction::Sync(enabled) => proxy
            .set_fan_sync(enabled)
            .await
            .map_err(|e| format!("daemon SetFanSync failed: {e}"))?,
    }
    Ok(())
}

async fn apply_profile(profile: String) -> Result<(), String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("session DBus unavailable: {e}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|e| format!("failed to connect to daemon proxy: {e}"))?;
    proxy
        .set_profile(&profile)
        .await
        .map_err(|e| format!("daemon SetProfile failed: {e}"))?;
    Ok(())
}

async fn apply_gpu_mode(mode: String) -> Result<(), String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("session DBus unavailable: {e}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|e| format!("failed to connect to daemon proxy: {e}"))?;
    proxy
        .set_gpu_mode(&mode)
        .await
        .map_err(|e| format!("daemon SetGpuMode failed: {e}"))?;
    Ok(())
}

async fn apply_battery_limit(limit: u8) -> Result<(), String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("session DBus unavailable: {e}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|e| format!("failed to connect to daemon proxy: {e}"))?;
    proxy
        .set_battery_limit(limit as u64)
        .await
        .map_err(|e| format!("daemon SetBatteryLimit failed: {e}"))?;
    Ok(())
}

async fn apply_cpu_actions(actions: Vec<PendingCpuAction>) -> Result<(), String> {
    if actions.is_empty() {
        return Ok(());
    }

    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("session DBus unavailable: {e}"))?;
    let proxy = Daemon1Proxy::new(&conn)
        .await
        .map_err(|e| format!("failed to connect to daemon proxy: {e}"))?;

    for action in actions {
        match action {
            PendingCpuAction::Turbo(enabled) => {
                proxy
                    .set_cpu_turbo(enabled)
                    .await
                    .map_err(|e| format!("daemon SetCpuTurbo failed: {e}"))?;
            }
            PendingCpuAction::PowerMode(mode) => {
                proxy
                    .set_cpu_power_mode(&mode)
                    .await
                    .map_err(|e| format!("daemon SetCpuPowerMode failed: {e}"))?;
            }
            PendingCpuAction::Governor(governor) => {
                proxy
                    .set_cpu_governor(&governor)
                    .await
                    .map_err(|e| format!("daemon SetCpuGovernor failed: {e}"))?;
            }
            PendingCpuAction::Epp(epp) => {
                proxy
                    .set_cpu_epp(&epp)
                    .await
                    .map_err(|e| format!("daemon SetCpuEpp failed: {e}"))?;
            }
            PendingCpuAction::FreqLimits { min_mhz, max_mhz } => {
                let min_mhz = min_mhz.unwrap_or(0) as u64;
                let max_mhz = max_mhz.unwrap_or(0) as u64;
                if min_mhz > 0 && max_mhz > 0 && min_mhz > max_mhz {
                    return Err(format!(
                        "min frequency ({min_mhz} MHz) cannot exceed max frequency ({max_mhz} MHz)"
                    ));
                }
                proxy
                    .set_cpu_freq_limits(min_mhz, max_mhz)
                    .await
                    .map_err(|e| format!("daemon SetCpuFreqLimits failed: {e}"))?;
            }
            PendingCpuAction::CoreOnline { core_id, online } => {
                proxy
                    .set_cpu_core_online(core_id as u64, online)
                    .await
                    .map_err(|e| format!("daemon SetCpuCoreOnline failed: {e}"))?;
            }
        }
    }

    Ok(())
}

#[derive(Debug, Deserialize)]
struct GithubReleaseResponse {
    tag_name: String,
    html_url: String,
    body: Option<String>,
}

async fn check_for_updates(app_metadata: &AppMetadata) -> Result<UpdateState, String> {
    let repository_url = app_metadata
        .repository_url
        .as_deref()
        .ok_or_else(|| "Repository URL is not configured.".to_string())?;
    let (owner, repo) = trusted_github_repository(repository_url)
        .ok_or_else(|| "Repository URL is not a supported GitHub repository.".to_string())?;

    let client = build_github_client(app_metadata)?;
    let url = reqwest::Url::parse(&format!(
        "https://api.github.com/repos/{owner}/{repo}/releases/latest"
    ))
    .map_err(|_| "The update checker could not build its GitHub request.".to_string())?;
    let release = fetch_github_release(&client, url).await?;
    let release_page_url =
        release_page_url_for_update(Some(repository_url), Some(&release.html_url)).ok_or_else(
            || "The repository URL is not a supported GitHub repository.".to_string(),
        )?;
    if release_page_url.as_str() != release.html_url {
        warn!("GitHub returned an untrusted release URL; using the trusted releases page.");
    }

    let last_checked_unix = now_unix_timestamp();
    let latest_version = release.tag_name.trim().to_string();
    let release_notes_full = trim_release_notes(release.body);
    let release_notes_preview = release_notes_full
        .as_deref()
        .map(release_notes_preview_text);
    let comparison = compare_versions(&app_metadata.version, &release.tag_name);
    let (status_text, last_result_text, update_action_label, update_action_subtitle) =
        match comparison {
            Some(std::cmp::Ordering::Less) => {
                (
                    format!("Update available: {latest_version}"),
                    format!("Latest GitHub release: {latest_version}"),
                    update_action_label().to_string(),
                    update_action_subtitle(),
                )
            }
            Some(std::cmp::Ordering::Equal) => (
                "You are up to date".to_string(),
                format!(
                    "Installed version {} matches the latest GitHub release.",
                    app_metadata.version
                ),
                update_action_label().to_string(),
                "Review release notes or download another build from GitHub.".to_string(),
            ),
            Some(std::cmp::Ordering::Greater) => (
                "Installed build is newer than the latest release".to_string(),
                format!(
                    "Installed version {} is newer than the latest published release {latest_version}.",
                    app_metadata.version
                ),
                update_action_label().to_string(),
                "Review the latest published release in your browser.".to_string(),
            ),
            None => (
                "Latest release found, but versions could not be compared".to_string(),
                format!(
                    "Latest GitHub release: {latest_version}. The installed and latest version strings could not be compared automatically."
                ),
                update_action_label().to_string(),
                "Version comparison was inconclusive, so the latest release page will open instead of attempting an in-place update."
                    .to_string(),
            ),
        };

    Ok(UpdateState {
        latest_version: Some(latest_version),
        status_text,
        last_result_text,
        last_checked_unix: Some(last_checked_unix),
        release_notes_preview,
        release_notes_full,
        release_page_url: Some(release_page_url.to_string()),
        update_action_label,
        update_action_subtitle,
    })
}

fn initial_update_state(app_metadata: &AppMetadata) -> UpdateState {
    let mut state = UpdateState {
        release_page_url: fallback_release_page_url(app_metadata.repository_url.as_deref())
            .map(|url| url.to_string()),
        ..UpdateState::default()
    };
    if state.release_page_url.is_none() {
        state.status_text = "Repository URL is not configured.".to_string();
        state.last_result_text =
            "Manual update checks are unavailable because the repository URL is missing."
                .to_string();
        state.update_action_subtitle = "Repository URL is not configured.".to_string();
    }
    state
}

fn update_check_failed_state(app_metadata: &AppMetadata, error: &str) -> UpdateState {
    UpdateState {
        status_text: "Could not check for updates".to_string(),
        last_result_text: friendly_update_error(error),
        last_checked_unix: Some(now_unix_timestamp()),
        release_page_url: fallback_release_page_url(app_metadata.repository_url.as_deref())
            .map(|url| url.to_string()),
        update_action_label: update_action_label().to_string(),
        update_action_subtitle: update_action_subtitle(),
        ..UpdateState::default()
    }
}

const UPDATE_SIGNATURE_REQUIRED_MESSAGE: &str = "Automatic binary replacement is disabled until a signed release manifest can be verified with a pinned public key.";
const UPDATE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const UPDATE_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const UPDATE_METADATA_MAX_BYTES: usize = 1024 * 1024;

fn update_action_label() -> &'static str {
    "Open Releases"
}

fn update_action_subtitle() -> String {
    format!(
        "{UPDATE_SIGNATURE_REQUIRED_MESSAGE} Opening the latest release page for manual download."
    )
}

fn build_github_client(app_metadata: &AppMetadata) -> Result<reqwest::Client, String> {
    build_github_client_with_timeouts(
        &format!("rog-helper-ui/{}", app_metadata.version),
        UPDATE_CONNECT_TIMEOUT,
        UPDATE_REQUEST_TIMEOUT,
    )
}

fn build_github_client_with_timeouts(
    user_agent: &str,
    connect_timeout: Duration,
    request_timeout: Duration,
) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(user_agent)
        .connect_timeout(connect_timeout)
        .timeout(request_timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "The update checker could not initialize its GitHub client.".to_string())
}

async fn fetch_github_release(
    client: &reqwest::Client,
    url: reqwest::Url,
) -> Result<GithubReleaseResponse, String> {
    let mut response = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| "Unable to reach GitHub right now.".to_string())?;

    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("No published GitHub releases were found for this project yet.".to_string());
    }
    if response.status().is_redirection() {
        return Err("GitHub redirected the release check; redirects are not followed.".to_string());
    }
    if !response.status().is_success() {
        return Err(format!(
            "GitHub returned {} while checking the latest release.",
            response.status()
        ));
    }

    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "GitHub returned an unexpected release response.".to_string())?
    {
        if body.len().saturating_add(chunk.len()) > UPDATE_METADATA_MAX_BYTES {
            return Err("GitHub returned release metadata that is too large.".to_string());
        }
        body.extend_from_slice(&chunk);
    }

    serde_json::from_slice(&body)
        .map_err(|_| "GitHub returned an unexpected release response.".to_string())
}

fn trusted_github_repository(repository_url: &str) -> Option<(String, String)> {
    let (owner, repo) = github_repo_from_url(repository_url)?;
    let valid_segment = |segment: &str| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    (valid_segment(&owner) && valid_segment(&repo)).then_some((owner, repo))
}

fn validated_release_page_url(repository_url: &str, candidate: &str) -> Option<reqwest::Url> {
    let (owner, repo) = trusted_github_repository(repository_url)?;
    let authority = candidate.split_once("://")?.1.split('/').next()?;
    if authority.contains('@') {
        return None;
    }
    let url = reqwest::Url::parse(candidate).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }

    let segments: Vec<_> = url.path_segments()?.collect();
    if segments.len() < 4
        || segments[0] != owner
        || segments[1] != repo
        || segments[2] != "releases"
    {
        return None;
    }
    match segments.as_slice() {
        [_, _, _, "latest"] => Some(url),
        [_, _, _, "tag", tag]
            if !tag.is_empty()
                && *tag != "."
                && *tag != ".."
                && tag
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-+~".contains(&byte)) =>
        {
            Some(url)
        }
        _ => None,
    }
}

fn fallback_release_page_url(repository_url: Option<&str>) -> Option<reqwest::Url> {
    let (owner, repo) = trusted_github_repository(repository_url?)?;
    reqwest::Url::parse(&format!(
        "https://github.com/{owner}/{repo}/releases/latest"
    ))
    .ok()
}

fn release_page_url_for_update(
    repository_url: Option<&str>,
    candidate: Option<&str>,
) -> Option<reqwest::Url> {
    candidate
        .and_then(|candidate| validated_release_page_url(repository_url?, candidate))
        .or_else(|| fallback_release_page_url(repository_url))
}

fn package_value(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn package_authors() -> String {
    if env!("CARGO_PKG_AUTHORS").trim().is_empty() {
        APP_AUTHORS_FALLBACK.to_string()
    } else {
        env!("CARGO_PKG_AUTHORS").replace(':', ", ")
    }
}

fn detect_repository_url() -> Option<String> {
    let manifest_repository = env!("CARGO_PKG_REPOSITORY").trim();
    if !manifest_repository.is_empty() {
        return canonicalize_git_remote_url(manifest_repository)
            .or_else(|| Some(manifest_repository.to_string()));
    }

    detect_git_remote_repository_url().or_else(|| {
        canonicalize_git_remote_url(APP_REPOSITORY_FALLBACK_URL)
            .or_else(|| Some(APP_REPOSITORY_FALLBACK_URL.to_string()))
    })
}

fn detect_git_remote_repository_url() -> Option<String> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    if !manifest_dir.exists() {
        return None;
    }

    let output = Command::new("git")
        .arg("-C")
        .arg(manifest_dir)
        .arg("config")
        .arg("--get")
        .arg("remote.origin.url")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    canonicalize_git_remote_url(raw.trim())
}

fn canonicalize_git_remote_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }

    let rest = trimmed
        .strip_prefix("git@github.com:")
        .or_else(|| trimmed.strip_prefix("ssh://git@github.com/"))
        .or_else(|| trimmed.strip_prefix("https://github.com/"))
        .or_else(|| trimmed.strip_prefix("http://github.com/"))?;

    let canonical = rest.trim_end_matches(".git").trim_end_matches('/');
    Some(format!("https://github.com/{canonical}"))
}

fn github_repo_from_url(url: &str) -> Option<(String, String)> {
    let canonical = canonicalize_git_remote_url(url)?;
    let path = canonical.strip_prefix("https://github.com/")?;
    let mut parts = path.split('/');
    let owner = parts.next()?.trim();
    let repo = parts.next()?.trim();
    if owner.is_empty() || repo.is_empty() || parts.next().is_some() {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

fn detect_maintainer_name(authors: &str, repository_url: Option<&str>) -> String {
    let preferred_author = authors
        .split(',')
        .map(str::trim)
        .filter(|author| !author.is_empty())
        .find(|author| {
            let normalized = author.to_ascii_lowercase();
            !normalized.contains("contributors")
        })
        .map(|author| {
            author
                .split('<')
                .next()
                .unwrap_or(author)
                .trim()
                .to_string()
        });

    preferred_author
        .or_else(|| {
            repository_url
                .and_then(github_repo_from_url)
                .map(|(owner, _)| owner)
        })
        .unwrap_or_else(|| APP_AUTHORS_FALLBACK.to_string())
}

fn release_notes_preview_text(notes: &str) -> String {
    let preview = notes
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(4)
        .collect::<Vec<_>>()
        .join(" ");
    truncate_text(&preview, 220)
}

fn trim_release_notes(body: Option<String>) -> Option<String> {
    body.and_then(|body| {
        let trimmed = body.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn truncate_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }

    let mut truncated = text.chars().take(max_chars).collect::<String>();
    truncated.push_str("...");
    truncated
}

fn compare_versions(current: &str, latest: &str) -> Option<std::cmp::Ordering> {
    let current = parse_version_for_compare(current)?;
    let latest = parse_version_for_compare(latest)?;
    Some(current.cmp(&latest))
}

fn parse_version_for_compare(raw: &str) -> Option<semver::Version> {
    let trimmed = raw.trim();
    let start = trimmed.find(|ch: char| ch.is_ascii_digit())?;
    let tail = &trimmed[start..];
    let end = tail
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '+')))
        .unwrap_or(tail.len());
    let candidate = &tail[..end];

    let suffix_start = candidate.find(['-', '+']).unwrap_or(candidate.len());
    let core = &candidate[..suffix_start];
    let suffix = &candidate[suffix_start..];

    let parts = core.split('.').collect::<Vec<_>>();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    if parts
        .iter()
        .any(|part| part.is_empty() || !part.chars().all(|ch| ch.is_ascii_digit()))
    {
        return None;
    }

    let mut normalized_parts = parts;
    while normalized_parts.len() < 3 {
        normalized_parts.push("0");
    }

    semver::Version::parse(&format!(
        "{}.{}.{}{}",
        normalized_parts[0], normalized_parts[1], normalized_parts[2], suffix
    ))
    .ok()
}

fn now_unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn format_timestamp_local(timestamp: i64) -> String {
    if let Ok(datetime) = glib::DateTime::from_unix_local(timestamp) {
        if let Ok(formatted) = datetime.format("%Y-%m-%d %H:%M:%S") {
            return formatted.to_string();
        }
    }
    format!("unix:{timestamp}")
}

fn load_app_settings() -> AppConfig {
    let mut loaded = match config_path() {
        Ok(path) if path.exists() => load_config(&path),
        Ok(_) => legacy_ui_config_path()
            .ok()
            .and_then(|path| fs::read_to_string(path).ok())
            .map(|contents| parse_legacy_ui_config(&contents))
            .unwrap_or_else(|| rog_core::ConfigLoad {
                config: AppConfig::default(),
                source: rog_core::ConfigSource::Defaults,
                warnings: Vec::new(),
            }),
        Err(error) => {
            warn!("{error}");
            return AppConfig::default();
        }
    };
    for warning in loaded.warnings.drain(..) {
        warn!("{warning}");
    }
    if let Ok(enabled) = autostart_enabled() {
        loaded.config.ui.launch_on_login = enabled;
    }
    loaded.config
}

fn persist_settings_change<F>(
    shared: &Arc<Mutex<SharedUiState>>,
    update: F,
) -> Result<AppConfig, String>
where
    F: FnOnce(&mut AppConfig),
{
    let current = shared
        .lock()
        .map_err(|_| "Unable to update settings right now.".to_string())?
        .settings
        .clone();
    let mut next = current.clone();
    update(&mut next);
    validate_config(&next)?;
    if current.ui.launch_on_login != next.ui.launch_on_login
        || current.ui.start_minimized_to_tray != next.ui.start_minimized_to_tray
    {
        sync_autostart(&next.ui)?;
    }

    let mut st = shared
        .lock()
        .map_err(|_| "Unable to update settings right now.".to_string())?;
    st.settings = next.clone();
    st.pending_config_save = Some(next.clone());
    st.mark_render_dirty();
    Ok(next)
}

fn queue_saved_profile_action(
    shared: &Arc<Mutex<SharedUiState>>,
    action: PendingSavedProfileAction,
) {
    let name = match &action {
        PendingSavedProfileAction::Create { name, .. } => Some(name.as_str()),
        PendingSavedProfileAction::Update(profile) => Some(profile.name.as_str()),
        PendingSavedProfileAction::Delete(_) => None,
    };
    if name.is_some_and(|name| name.trim().is_empty() || name.trim().len() > 64) {
        if let Ok(mut st) = shared.lock() {
            st.pending_toast = Some(("Profile name must contain 1 to 64 characters.".into(), true));
            st.mark_render_dirty();
        }
        return;
    }
    if let PendingSavedProfileAction::Update(profile) = &action {
        if let Err(error) = rog_core::validate_profile(profile) {
            if let Ok(mut st) = shared.lock() {
                st.pending_toast = Some((error, true));
                st.mark_render_dirty();
            }
            return;
        }
    }
    if let Ok(mut st) = shared.lock() {
        if st.saved_profile_action_in_progress {
            return;
        }
        st.pending_saved_profile_action = Some(action);
        st.saved_profile_action_in_progress = true;
        st.mark_render_dirty();
    }
}

fn sync_saved_profile_form(
    shared: &Arc<Mutex<SharedUiState>>,
    syncing: &Rc<std::cell::Cell<bool>>,
    name: &gtk::Entry,
    platform: &gtk::ComboBoxText,
    charge_enabled: &gtk::Switch,
    charge_limit: &gtk::SpinButton,
    requested_charge_enabled: Option<bool>,
) {
    if syncing.get() {
        return;
    }
    let platform_profile = match platform.active_id().as_deref() {
        Some("silent") => Some(PerformanceProfile::Silent),
        Some("balanced") => Some(PerformanceProfile::Balanced),
        Some("turbo") => Some(PerformanceProfile::Turbo),
        _ => None,
    };
    let charge_enabled = requested_charge_enabled.unwrap_or_else(|| charge_enabled.is_active());
    let charge_limit_value = charge_limit.value().round().clamp(40.0, 100.0) as u8;
    let battery_charge_limit = charge_enabled.then_some(charge_limit_value);
    let name = name.text().to_string();
    if let Ok(mut st) = shared.lock() {
        let saved_charge_limit_value = st.saved_profile_charge_limit_value;
        if let Some(draft) = st.saved_profile_draft.as_mut() {
            let changed = draft.name != name
                || draft.settings.platform_profile != platform_profile
                || draft.settings.battery_charge_limit != battery_charge_limit
                || saved_charge_limit_value != charge_limit_value;
            draft.name = name.clone();
            draft.settings.platform_profile = platform_profile;
            draft.settings.battery_charge_limit = battery_charge_limit;
            st.saved_profile_charge_limit_value = charge_limit_value;
            if changed {
                st.mark_render_dirty();
            }
        } else if st.selected_saved_profile_id.is_none() {
            let draft = &mut st.saved_profile_creation_draft;
            let changed = draft.name != name
                || draft.settings.platform_profile != platform_profile
                || draft.settings.battery_charge_limit != battery_charge_limit
                || draft.charge_limit_value != charge_limit_value;
            draft.name = name;
            draft.settings.platform_profile = platform_profile;
            draft.settings.battery_charge_limit = battery_charge_limit;
            draft.charge_limit_value = charge_limit_value;
            if changed {
                st.mark_render_dirty();
            }
        }
    }
    charge_limit.set_sensitive(charge_enabled);
}

fn sync_saved_profile_editor_widgets(
    syncing: &std::cell::Cell<bool>,
    name: &gtk::Entry,
    platform: &gtk::ComboBoxText,
    charge_enabled: &gtk::Switch,
    charge_limit: &gtk::SpinButton,
    existing: Option<(&NamedProfile, u8)>,
    creation: &SavedProfileCreationDraft,
) {
    let (target_name, target_platform, target_limit, target_value) =
        if let Some((profile, value)) = existing {
            (
                profile.name.as_str(),
                match profile.settings.platform_profile {
                    Some(PerformanceProfile::Silent) => "silent",
                    Some(PerformanceProfile::Balanced) => "balanced",
                    Some(PerformanceProfile::Turbo) => "turbo",
                    _ => "unchanged",
                },
                profile.settings.battery_charge_limit,
                value,
            )
        } else {
            (
                creation.name.as_str(),
                match creation.settings.platform_profile {
                    Some(PerformanceProfile::Silent) => "silent",
                    Some(PerformanceProfile::Balanced) => "balanced",
                    Some(PerformanceProfile::Turbo) => "turbo",
                    _ => "unchanged",
                },
                creation.settings.battery_charge_limit,
                creation.charge_limit_value,
            )
        };
    syncing.set(true);
    if name.text().as_str() != target_name {
        name.set_text(target_name);
    }
    if platform.active_id().as_deref() != Some(target_platform) {
        platform.set_active_id(Some(target_platform));
    }
    if charge_enabled.is_active() != target_limit.is_some() {
        charge_enabled.set_active(target_limit.is_some());
    }
    if charge_limit.value().round() as u8 != target_value {
        charge_limit.set_value(target_value as f64);
    }
    if charge_limit.is_sensitive() != target_limit.is_some() {
        charge_limit.set_sensitive(target_limit.is_some());
    }
    syncing.set(false);
}

fn sync_combo_box_text_items(
    combo: &gtk::ComboBoxText,
    rendered: &mut Vec<(Option<String>, String)>,
    items: &[(Option<String>, String)],
    active: Option<u32>,
) {
    if rendered != items {
        combo.remove_all();
        for (id, label) in items {
            combo.append(id.as_deref(), label);
        }
        *rendered = items.to_vec();
    }
    if combo.active() != active {
        combo.set_active(active);
    }
}

fn saved_profile_form_settings(
    shared: &Arc<Mutex<SharedUiState>>,
    platform: &gtk::ComboBoxText,
    charge_enabled: &gtk::Switch,
    charge_limit: &gtk::SpinButton,
    copy_selected: bool,
) -> ProfileSettings {
    let mut settings = if copy_selected {
        shared
            .lock()
            .ok()
            .and_then(|st| {
                st.saved_profile_draft
                    .as_ref()
                    .map(|draft| draft.settings.clone())
            })
            .unwrap_or_default()
    } else {
        ProfileSettings::default()
    };
    settings.platform_profile = match platform.active_id().as_deref() {
        Some("silent") => Some(PerformanceProfile::Silent),
        Some("balanced") => Some(PerformanceProfile::Balanced),
        Some("turbo") => Some(PerformanceProfile::Turbo),
        _ => None,
    };
    settings.battery_charge_limit = charge_enabled
        .is_active()
        .then(|| charge_limit.value().round().clamp(40.0, 100.0) as u8);
    settings
}

fn autostart_file_path() -> Result<PathBuf, String> {
    Ok(xdg_config_home()?
        .join("autostart")
        .join(AUTOSTART_DESKTOP_FILE_NAME))
}

fn xdg_config_home() -> Result<PathBuf, String> {
    if let Some(value) = std::env::var_os("XDG_CONFIG_HOME") {
        if !value.is_empty() {
            return Ok(PathBuf::from(value));
        }
    }

    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".config"))
        .ok_or_else(|| "HOME is not set, so settings cannot be saved.".to_string())
}

fn autostart_enabled() -> Result<bool, String> {
    Ok(autostart_status()?.enabled)
}

#[derive(Debug, PartialEq, Eq)]
struct AutostartStatus {
    enabled: bool,
    message: Option<&'static str>,
}

fn autostart_status_message() -> String {
    match autostart_status() {
        Ok(status) => status
            .message
            .unwrap_or("Start rog-helper when the user session starts.")
            .to_string(),
        Err(error) => format!("Autostart status unavailable: {error}"),
    }
}

fn autostart_status() -> Result<AutostartStatus, String> {
    let path = autostart_file_path()?;
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(AutostartStatus {
                enabled: false,
                message: None,
            })
        }
        Err(error) => return Err(format!("Unable to read autostart entry: {error}")),
    };

    let expected = autostart_desktop_entry_for_current_installation(&rog_core::UiPreferences {
        start_minimized_to_tray: contents
            .lines()
            .any(|line| line.trim().starts_with("Exec=") && line.contains(START_MINIMIZED_ARG)),
        ..rog_core::UiPreferences::default()
    })?;
    let expected_exec = expected
        .lines()
        .find(|line| line.starts_with("Exec="))
        .unwrap_or_default();
    let target_exists = if expected_exec.starts_with("Exec=flatpak run ") {
        true
    } else {
        desktop_entry_exec_path(expected_exec).is_some_and(|target| target.is_file())
    };
    Ok(autostart_status_for_entry(
        &contents,
        expected_exec,
        target_exists,
    ))
}

fn autostart_status_for_entry(
    contents: &str,
    expected_exec: &str,
    target_exists: bool,
) -> AutostartStatus {
    if !is_rog_helper_autostart(contents) {
        return AutostartStatus {
            enabled: false,
            message: Some("A different autostart entry uses the rog-helper filename."),
        };
    }
    let disabled = contents.lines().map(str::trim).any(|line| {
        key_value_is(line, "Hidden", "true")
            || key_value_is(line, "X-GNOME-Autostart-enabled", "false")
    });
    let matches_install =
        target_exists && contents.lines().any(|line| line.trim() == expected_exec);
    AutostartStatus {
        enabled: !disabled && matches_install,
        message: (!matches_install)
            .then_some("Saved autostart entry is stale or its executable is unavailable."),
    }
}

fn desktop_entry_exec_path(exec: &str) -> Option<PathBuf> {
    let argument = exec.strip_prefix("Exec=\"")?;
    let mut path = String::new();
    let mut escaped = false;
    for ch in argument.chars() {
        if escaped {
            path.push(ch);
            escaped = false;
        } else {
            match ch {
                '\\' => escaped = true,
                '"' => return Some(PathBuf::from(path)),
                _ => path.push(ch),
            }
        }
    }
    None
}

fn is_rog_helper_autostart(contents: &str) -> bool {
    contents.contains("X-Rog-Helper-Autostart=true")
        || [false, true]
            .into_iter()
            .any(|minimized| contents == legacy_autostart_desktop_entry(minimized))
}

fn legacy_autostart_desktop_entry(minimized: bool) -> String {
    let exec = if minimized {
        format!("{APP_BINARY_NAME} {START_MINIMIZED_ARG}")
    } else {
        APP_BINARY_NAME.to_string()
    };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=rog-helper\n\
         Comment=Control ASUS ROG power, GPU, battery, and diagnostics on Linux\n\
         Exec={exec}\n\
         Icon={APP_ICON_NAME}\n\
         Terminal=false\n\
         StartupNotify=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

fn key_value_is(line: &str, key: &str, expected_value: &str) -> bool {
    let Some((raw_key, raw_value)) = line.split_once('=') else {
        return false;
    };
    raw_key.trim().eq_ignore_ascii_case(key)
        && raw_value.trim().eq_ignore_ascii_case(expected_value)
}

fn sync_autostart(settings: &rog_core::UiPreferences) -> Result<(), String> {
    let path = autostart_file_path()?;
    let entry = if settings.launch_on_login {
        Some(autostart_desktop_entry_for_current_installation(settings)?)
    } else {
        None
    };
    sync_autostart_entry(&path, settings.launch_on_login, entry.as_deref())
}

fn sync_autostart_entry(path: &Path, enabled: bool, entry: Option<&str>) -> Result<(), String> {
    if !enabled {
        match fs::read_to_string(path) {
            Ok(contents) if is_rog_helper_autostart(&contents) => {
                fs::remove_file(path)
                    .map_err(|error| format!("Unable to remove autostart entry: {error}"))?;
            }
            Ok(_) => {
                return Err(
                    "Autostart path is owned by another desktop entry; it was preserved."
                        .to_string(),
                )
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Unable to inspect autostart entry: {error}")),
        }
        return Ok(());
    }

    let parent = path
        .parent()
        .ok_or_else(|| "Unable to determine the autostart directory.".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Unable to create autostart directory: {error}"))?;
    if let Ok(contents) = fs::read_to_string(path) {
        if !is_rog_helper_autostart(&contents) {
            return Err(
                "Autostart path is owned by another desktop entry; it was preserved.".to_string(),
            );
        }
    }
    fs::write(
        path,
        entry.ok_or_else(|| "Autostart entry was not generated.".to_string())?,
    )
    .map_err(|error| format!("Unable to save autostart entry: {error}"))
}

#[cfg(test)]
fn autostart_desktop_entry(settings: &rog_core::UiPreferences) -> String {
    autostart_desktop_entry_for_path(settings, Path::new("/usr/bin/rog-helper-ui"))
        .expect("fixture executable path must be absolute")
}

fn autostart_desktop_entry_for_current_installation(
    settings: &rog_core::UiPreferences,
) -> Result<String, String> {
    if std::env::var_os("FLATPAK_ID").is_some() {
        let app_id = std::env::var("FLATPAK_ID")
            .map_err(|_| "Flatpak application ID is not valid UTF-8.".to_string())?;
        return autostart_desktop_entry_for_flatpak(settings, &app_id);
    }

    let executable = if let Some(appimage) = std::env::var_os("APPIMAGE") {
        PathBuf::from(appimage)
    } else {
        std::env::current_exe().map_err(|error| {
            format!("Unable to resolve the application executable for autostart: {error}")
        })?
    };
    if !executable.is_file() {
        return Err(
            "The application executable no longer exists; autostart was not enabled.".to_string(),
        );
    }
    autostart_desktop_entry_for_path(settings, &executable)
}

fn autostart_desktop_entry_for_flatpak(
    settings: &rog_core::UiPreferences,
    app_id: &str,
) -> Result<String, String> {
    if !valid_flatpak_app_id(app_id) {
        return Err("Flatpak application ID is empty or invalid.".to_string());
    }
    let exec = format!("flatpak run --command={APP_BINARY_NAME} {app_id}");
    Ok(autostart_desktop_entry_with_exec(settings, &exec))
}

fn valid_flatpak_app_id(app_id: &str) -> bool {
    let components = app_id.split('.').collect::<Vec<_>>();
    components.len() >= 3
        && components.iter().all(|component| {
            component
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_alphabetic())
                && component
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        })
}

fn autostart_desktop_entry_for_path(
    settings: &rog_core::UiPreferences,
    executable: &Path,
) -> Result<String, String> {
    if !executable.is_absolute() {
        return Err("The application executable path is not absolute.".to_string());
    }
    let executable = desktop_entry_exec_arg(executable)?;
    Ok(autostart_desktop_entry_with_exec(settings, &executable))
}

fn autostart_desktop_entry_with_exec(
    settings: &rog_core::UiPreferences,
    base_exec: &str,
) -> String {
    let exec = if settings.start_minimized_to_tray {
        format!("{base_exec} {START_MINIMIZED_ARG}")
    } else {
        base_exec.to_string()
    };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=rog-helper\n\
         Comment=Control ASUS ROG power, GPU, battery, and diagnostics on Linux\n\
         Exec={exec}\n\
         X-Rog-Helper-Autostart=true\n\
         Icon={APP_ICON_NAME}\n\
         Terminal=false\n\
         StartupNotify=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

fn desktop_entry_exec_arg(path: &Path) -> Result<String, String> {
    if !path.is_absolute() {
        return Err("The application executable path is not absolute.".to_string());
    }
    let value = path
        .to_str()
        .ok_or_else(|| "The executable path is not valid UTF-8 for a desktop entry.".to_string())?;
    let mut quoted = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' | '"' | '`' | '$' => {
                quoted.push('\\');
                quoted.push(ch);
            }
            '\n' | '\r' => return Err("The executable path contains a newline.".to_string()),
            _ => quoted.push(ch),
        }
    }
    quoted.push('"');
    Ok(quoted)
}

fn open_uri_with_feedback(shared: &Arc<Mutex<SharedUiState>>, uri: &str, error_message: &str) {
    if uri.trim().is_empty() {
        if let Ok(mut st) = shared.lock() {
            st.pending_toast = Some((error_message.to_string(), true));
        }
        return;
    }

    if let Err(error) =
        gtk::gio::AppInfo::launch_default_for_uri(uri, None::<&gtk::gio::AppLaunchContext>)
    {
        warn!("failed to open external URI {uri}: {error}");
        if let Ok(mut st) = shared.lock() {
            st.pending_toast = Some((error_message.to_string(), true));
        }
    }
}

fn friendly_update_error(error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    if lower.contains("repository url is not configured") {
        "Repository URL is not configured.".to_string()
    } else if lower.contains("supported github repository") {
        "The repository URL is not a supported GitHub repository.".to_string()
    } else if lower.contains("no published github releases") {
        "No published GitHub releases were found for this project yet.".to_string()
    } else if lower.contains("unable to reach github") {
        "Unable to reach GitHub right now.".to_string()
    } else if lower.contains("unexpected release response") {
        "GitHub returned an unexpected release response.".to_string()
    } else if lower.contains("github returned") {
        "GitHub did not accept the update check right now.".to_string()
    } else {
        "Unable to check for updates right now.".to_string()
    }
}

fn ov<T>(v: T) -> OwnedValue
where
    T: Into<Value<'static>>,
{
    OwnedValue::try_from(v.into()).expect("OwnedValue conversion should succeed")
}

fn summary_from_state(
    t: &TelemetrySnapshot,
    profile: Option<&str>,
    gpu_mode: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    if let Some(p) = t.power_source {
        parts.push(power_source_label(p).to_string());
    }
    if let Some(b) = t.battery_percent {
        parts.push(format!("{b:.0}%"));
    }
    if let Some(c) = t.cpu_temp_c {
        parts.push(format!("CPU {c:.0}C"));
    }
    if let Some(g) = t.gpu_temp_c {
        parts.push(format!("GPU {g:.0}C"));
    }
    if let Some(profile) = profile.filter(|value| !value.trim().is_empty()) {
        parts.push(format!("Profile {profile}"));
    }
    if let Some(gpu_mode) = gpu_mode.filter(|value| !value.trim().is_empty()) {
        parts.push(format!("Mode {gpu_mode}"));
    }
    if parts.is_empty() {
        "rog-helper".to_string()
    } else {
        parts.join(" | ")
    }
}

fn power_source_label(source: PowerSource) -> &'static str {
    match source {
        PowerSource::Ac => "AC",
        PowerSource::Battery => "Battery",
    }
}

fn push_history(buf: &mut Vec<f32>, value: Option<f32>, max_samples: usize) {
    buf.push(value.filter(|value| value.is_finite()).unwrap_or(f32::NAN));
    if buf.len() > max_samples {
        let drop_n = buf.len() - max_samples;
        buf.drain(..drop_n);
    }
}

fn thermal_sensor_rows(
    sensors: &[ThermalSensor],
    histories: &[ThermalHistorySnapshot],
) -> Vec<(String, String, String)> {
    if sensors.is_empty() {
        return vec![(
            "thermal:none".into(),
            "Thermal sensors".into(),
            "No kernel temperature sensors discovered.".into(),
        )];
    }
    let mut ordered = sensors.iter().take(128).collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        let left_core = left
            .original_label
            .strip_prefix("Core ")
            .and_then(|label| label.parse::<u32>().ok());
        let right_core = right
            .original_label
            .strip_prefix("Core ")
            .and_then(|label| label.parse::<u32>().ok());
        left.provider
            .cmp(&right.provider)
            .then_with(|| left.component.cmp(&right.component))
            .then_with(|| match (left_core, right_core) {
                (Some(left), Some(right)) => left.cmp(&right),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => left.original_label.cmp(&right.original_label),
            })
    });
    ordered
        .into_iter()
        .map(|sensor| {
            let reading = sensor
                .value
                .filter(|value| value.is_finite())
                .map(|value| format!("{value:.1} {}", sensor.unit))
                .unwrap_or_else(|| format!("Unavailable ({})", sensor.availability));
            let stats = histories
                .iter()
                .find(|history| history.sensor_id == sensor.id)
                .map(|history| {
                    let values = [
                        ("min", history.stats.minimum),
                        ("max", history.stats.maximum),
                        ("avg", history.stats.average),
                    ]
                    .into_iter()
                    .filter_map(|(label, value)| {
                        value.map(|value| format!("{label} {value:.1} {}", sensor.unit))
                    })
                    .collect::<Vec<_>>();
                    format!(
                        "{} ({} samples, {} unavailable)",
                        values.join(", "),
                        history.stats.sample_count,
                        history.stats.unavailable_count
                    )
                });
            (
                sensor.id.clone(),
                sensor.original_label.clone(),
                format!(
                    "{} · component {} · provider {} · identity confidence {} · collected {} · source sample age {}",
                    reading,
                    sensor.component,
                    sensor.provider,
                    sensor.identity_confidence,
                    format_timestamp_local((sensor.collected_at_ms / 1000) as i64),
                    sensor.hardware_sample_age_ms
                        .map(|age| format!("{age} ms"))
                        .unwrap_or_else(|| "unknown".into()),
                ) + &stats.map(|stats| format!(" · {stats}")).unwrap_or_default(),
            )
        })
        .collect()
}

fn thermal_sensor_is_selectable(sensors: &[ThermalSensor], id: &str) -> bool {
    sensors.iter().any(|sensor| {
        sensor.id == id
            && (sensor.id.starts_with("hwmon:") || sensor.id.starts_with("thermal:"))
            && sensor.unit == "°C"
            && sensor.availability == "available"
            && sensor.value.is_some_and(f32::is_finite)
            && !matches!(sensor.id.as_str(), "cpu.package" | "gpu.core")
            && !sensor.id.starts_with("fan.rpm.")
    })
}

fn thermal_history_points(
    histories: &[ThermalHistorySnapshot],
    sensor_id: &str,
    range_seconds: u64,
) -> Vec<HistoryPoint> {
    let Some(history) = histories
        .iter()
        .find(|history| history.sensor_id == sensor_id)
    else {
        return Vec::new();
    };
    history
        .windows
        .iter()
        .find(|window| window.range_seconds == range_seconds)
        .map(|window| window.points.clone())
        .unwrap_or_else(|| history.points.clone())
}

fn thermal_history_stats_text(histories: &[ThermalHistorySnapshot], range_seconds: u64) -> String {
    histories
        .iter()
        .take(rog_core::MAX_TRANSMITTED_SENSORS)
        .map(|history| {
            let unit = match history.metric {
                ThermalHistoryMetric::TemperatureCelsius => "°C",
                ThermalHistoryMetric::FanRpm => "RPM",
            };
            let selected_window = history
                .windows
                .iter()
                .find(|window| window.range_seconds == range_seconds);
            let window_points = selected_window
                .map(|window| window.points.as_slice())
                .unwrap_or(&[]);
            let values = window_points
                .iter()
                .filter_map(|point| point.value.filter(|value| value.is_finite()))
                .collect::<Vec<_>>();
            let window_stats = if let Some(stats) = selected_window
                .map(|window| &window.stats)
                .filter(|stats| stats.sample_count > 0 || stats.unavailable_count > 0)
            {
                format!(
                    "min {} · max {} · avg {} · {} samples · {} missing",
                    stats.minimum.map(|value| format!("{value:.1} {unit}")).unwrap_or_else(|| "—".into()),
                    stats.maximum.map(|value| format!("{value:.1} {unit}")).unwrap_or_else(|| "—".into()),
                    stats.average.map(|value| format!("{value:.1} {unit}")).unwrap_or_else(|| "—".into()),
                    stats.sample_count,
                    stats.unavailable_count,
                )
            } else if values.is_empty() {
                "selected-window stats unavailable".into()
            } else {
                format!(
                    "chart points min {:.1} {unit} · max {:.1} {unit} · avg {:.1} {unit}",
                    values.iter().copied().reduce(f32::min).unwrap_or_default(),
                    values.iter().copied().reduce(f32::max).unwrap_or_default(),
                    values.iter().map(|value| f64::from(*value)).sum::<f64>()
                        / values.len() as f64,
                )
            };
            format!(
                "{}\nSession · min {} · max {} · avg {} · {} samples · {} missing\nSelected {range_seconds}s · {window_stats}",
                thermal_history_label(&history.sensor_id),
                history.stats.minimum.map(|value| format!("{value:.1} {unit}")).unwrap_or_else(|| "—".into()),
                history.stats.maximum.map(|value| format!("{value:.1} {unit}")).unwrap_or_else(|| "—".into()),
                history.stats.average.map(|value| format!("{value:.1} {unit}")).unwrap_or_else(|| "—".into()),
                history.stats.sample_count,
                history.stats.unavailable_count,
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn thermal_history_label(sensor_id: &str) -> &str {
    match sensor_id {
        "cpu.package" => "CPU",
        "gpu.core" => "GPU",
        "fan.rpm.asus-wmi:cpu" => "CPU fan",
        "fan.rpm.asus-wmi:gpu" => "GPU fan",
        "fan.rpm.asus-wmi:mid" => "Mid fan",
        _ => sensor_id,
    }
}

fn group_recent_thermal_diagnostics(
    events: &[ThermalDiagnosticEvent],
    limit: usize,
) -> Vec<Vec<ThermalDiagnosticEvent>> {
    let mut groups: Vec<Vec<ThermalDiagnosticEvent>> = Vec::new();
    for event in events.iter().rev().take(limit) {
        if let Some(group) = groups.iter_mut().find(|group| {
            group[0].source == event.source && group[0].explanation == event.explanation
        }) {
            group.push(event.clone());
        } else {
            groups.push(vec![event.clone()]);
        }
    }
    groups
}

fn gpu_history_has_finite_samples(temperatures: &[f32], utilization: &[f32]) -> bool {
    temperatures.iter().any(|sample| sample.is_finite())
        || utilization.iter().any(|sample| sample.is_finite())
}

fn telemetry_from_dbus(map: HashMap<String, OwnedValue>) -> TelemetrySnapshot {
    let ts = dbus_decode::unsigned(&map, dbus_keys::telemetry::TIMESTAMP_MS).unwrap_or(0);

    let mut t = TelemetrySnapshot::empty_now(ts);

    if let Some(v) = dbus_decode::float(&map, dbus_keys::telemetry::CPU_TEMP_C) {
        t.cpu_temp_c = Some(v as f32);
    }
    if let Some(v) = dbus_decode::float(&map, dbus_keys::telemetry::GPU_TEMP_C) {
        t.gpu_temp_c = Some(v as f32);
    }
    t.gpu_temp_collected_at_ms =
        dbus_decode::unsigned(&map, dbus_keys::telemetry::GPU_TEMP_COLLECTED_AT_MS);
    if let Some(v) = dbus_decode::float(&map, dbus_keys::telemetry::GPU_USAGE_PERCENT) {
        let usage = v as f32;
        if usage.is_finite() && (0.0..=100.0).contains(&usage) {
            t.gpu_usage_percent = Some(usage);
        }
    }
    t.gpu_vram_used_bytes = dbus_decode::unsigned(&map, dbus_keys::telemetry::GPU_VRAM_USED_BYTES);
    t.gpu_vram_total_bytes =
        dbus_decode::unsigned(&map, dbus_keys::telemetry::GPU_VRAM_TOTAL_BYTES);
    t.gpu_core_clock_mhz =
        dbus_decode::unsigned_u32(&map, dbus_keys::telemetry::GPU_CORE_CLOCK_MHZ);
    t.gpu_memory_clock_mhz =
        dbus_decode::unsigned_u32(&map, dbus_keys::telemetry::GPU_MEMORY_CLOCK_MHZ);
    if let Some(v) = dbus_decode::float(&map, dbus_keys::telemetry::GPU_POWER_W) {
        t.gpu_power_w = Some(v as f32);
    }
    t.gpu_index = dbus_decode::unsigned_u32(&map, dbus_keys::telemetry::GPU_INDEX);
    t.gpu_name = dbus_decode::string(&map, dbus_keys::telemetry::GPU_NAME);
    t.gpu_uuid = dbus_decode::string(&map, dbus_keys::telemetry::GPU_UUID);
    t.gpu_pci_bus_id = dbus_decode::string(&map, dbus_keys::telemetry::GPU_PCI_BUS_ID);
    t.gpu_telemetry_provider =
        dbus_decode::string(&map, dbus_keys::telemetry::GPU_TELEMETRY_PROVIDER);
    t.gpu_telemetry_status = dbus_decode::string(&map, dbus_keys::telemetry::GPU_TELEMETRY_STATUS);
    if let Some(temps) = map
        .get(dbus_keys::telemetry::TEMPS_C)
        .cloned()
        .and_then(|v| HashMap::<String, f64>::try_from(v).ok())
    {
        for (k, v) in temps {
            t.temps_c.insert(k, v as f32);
        }
    }
    if let Some(fans) = map
        .get(dbus_keys::telemetry::FANS_RPM)
        .cloned()
        .and_then(|v| HashMap::<String, u32>::try_from(v).ok())
    {
        for (k, v) in fans {
            t.fans_rpm.insert(k, v);
        }
    }
    if let Some(rows) = dbus_decode::rows(&map, dbus_keys::TELEMETRY_FAN_ROWS_KEY) {
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(fan) = fan_row_from_dbus(&row, t.timestamp_ms) {
                out.push(fan);
            }
        }
        t.fan_rows = out;
    } else if !t.fans_rpm.is_empty() {
        t.fan_rows = t
            .fans_rpm
            .iter()
            .map(|(label, rpm)| FanTelemetry {
                stable_id: format!("legacy:{label}"),
                hwmon_device: String::new(),
                hwmon_path: String::new(),
                input_path: String::new(),
                raw_label: None,
                display_label: label.clone(),
                rpm: Some(*rpm),
                source: "legacy_fans_rpm".to_string(),
                sampled_at_ms: t.timestamp_ms,
                freshness: "fresh".to_string(),
                telemetry_available: true,
                telemetry_reason: "legacy_numeric".to_string(),
            })
            .collect();
    }
    if let Some(rows) =
        dbus_decode::bounded_rows(&map, dbus_keys::TELEMETRY_THERMAL_SENSORS_KEY, 128)
    {
        t.thermal_sensors = rows
            .iter()
            .filter_map(|row| {
                Some(ThermalSensor {
                    id: dbus_decode::string(row, "id")?,
                    original_label: dbus_decode::string(row, "original_label")?,
                    name: dbus_decode::string(row, "name")?,
                    component: dbus_decode::string(row, "component")?,
                    value: dbus_decode::float(row, "value")
                        .map(|value| value as f32)
                        .filter(|value| value.is_finite()),
                    unit: dbus_decode::string(row, "unit")?,
                    provider: dbus_decode::string(row, "provider")?,
                    collected_at_ms: dbus_decode::unsigned(row, "collected_at_ms")?,
                    last_successful_at_ms: dbus_decode::unsigned(row, "last_successful_at_ms"),
                    hardware_sample_age_ms: dbus_decode::unsigned(row, "hardware_sample_age_ms"),
                    availability: dbus_decode::string(row, "availability")?,
                    identity_confidence: dbus_decode::string(row, "identity_confidence")?,
                    diagnostic_reason: dbus_decode::string(row, "diagnostic_reason"),
                })
            })
            .collect();
    }
    if let Some(rows) = dbus_decode::bounded_rows(&map, dbus_keys::TELEMETRY_THERMAL_HISTORY_KEY, 8)
    {
        t.thermal_history = rows
            .iter()
            .filter_map(|row| {
                let metric = match dbus_decode::string(row, "metric").as_deref() {
                    None | Some("temperature_celsius") => ThermalHistoryMetric::TemperatureCelsius,
                    Some("fan_rpm") => ThermalHistoryMetric::FanRpm,
                    _ => return None,
                };
                let windows = dbus_decode::bounded_rows(row, "windows", 4)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|window| {
                        Some(ThermalHistoryWindow {
                            range_seconds: dbus_decode::unsigned(window, "range_seconds")?,
                            stats: HistoryStats {
                                minimum: dbus_decode::float(window, "minimum")
                                    .map(|value| value as f32)
                                    .filter(|value| value.is_finite()),
                                maximum: dbus_decode::float(window, "maximum")
                                    .map(|value| value as f32)
                                    .filter(|value| value.is_finite()),
                                average: dbus_decode::float(window, "average")
                                    .map(|value| value as f32)
                                    .filter(|value| value.is_finite()),
                                sample_count: dbus_decode::unsigned(window, "sample_count")
                                    .and_then(|value| usize::try_from(value).ok())
                                    .unwrap_or_default(),
                                unavailable_count: dbus_decode::unsigned(
                                    window,
                                    "unavailable_count",
                                )
                                .and_then(|value| usize::try_from(value).ok())
                                .unwrap_or_default(),
                            },
                            points: thermal_history_points_from_dbus(window),
                        })
                    })
                    .collect();
                Some(ThermalHistorySnapshot {
                    sensor_id: dbus_decode::string(row, "sensor_id")?,
                    metric,
                    points: thermal_history_points_from_dbus(row),
                    stats: HistoryStats {
                        minimum: dbus_decode::float(row, "minimum")
                            .map(|value| value as f32)
                            .filter(|value| value.is_finite()),
                        maximum: dbus_decode::float(row, "maximum")
                            .map(|value| value as f32)
                            .filter(|value| value.is_finite()),
                        average: dbus_decode::float(row, "average")
                            .map(|value| value as f32)
                            .filter(|value| value.is_finite()),
                        sample_count: dbus_decode::unsigned(row, "sample_count")
                            .and_then(|value| usize::try_from(value).ok())?,
                        unavailable_count: dbus_decode::unsigned(row, "unavailable_count")
                            .and_then(|value| usize::try_from(value).ok())?,
                    },
                    windows,
                })
            })
            .collect();
    }
    if let Some(rows) =
        dbus_decode::bounded_rows(&map, dbus_keys::TELEMETRY_THERMAL_DIAGNOSTICS_KEY, 64)
    {
        t.thermal_diagnostics = rows
            .iter()
            .filter_map(|row| {
                Some(ThermalDiagnosticEvent {
                    timestamp_ms: dbus_decode::unsigned(row, "timestamp_ms")?,
                    source: bounded_thermal_text(dbus_decode::string(row, "source")?),
                    severity: bounded_thermal_text(dbus_decode::string(row, "severity")?),
                    evidence: bounded_thermal_text(dbus_decode::string(row, "evidence")?),
                    explanation: bounded_thermal_text(dbus_decode::string(row, "explanation")?),
                    limitations: bounded_thermal_text(dbus_decode::string(row, "limitations")?),
                })
            })
            .collect();
    }
    if let Some(v) = dbus_decode::float(&map, dbus_keys::telemetry::BATTERY_PERCENT) {
        t.battery_percent = Some(v as f32);
    }
    if let Some(v) = dbus_decode::boolean(&map, dbus_keys::telemetry::AC_ONLINE) {
        t.ac_online = Some(v);
    }
    if let Some(src) = map
        .get(dbus_keys::telemetry::POWER_SOURCE)
        .and_then(|v| <&str>::try_from(v).ok())
    {
        t.power_source = match src {
            "Ac" => Some(PowerSource::Ac),
            "Battery" => Some(PowerSource::Battery),
            _ => None,
        };
    }

    if let Some(src) = map
        .get("battery_state")
        .and_then(|v| <&str>::try_from(v).ok())
    {
        t.battery_state = Some(match src {
            "Charging" => BatteryState::Charging,
            "Discharging" => BatteryState::Discharging,
            "Empty" => BatteryState::Empty,
            "Full" => BatteryState::Full,
            "PendingCharge" => BatteryState::PendingCharge,
            "PendingDischarge" => BatteryState::PendingDischarge,
            "NotCharging" => BatteryState::NotCharging,
            _ => BatteryState::Unknown,
        });
    }

    if let Some(v) = map
        .get("battery_health_percent")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.battery_health_percent = Some(v as f32);
    }
    t.battery_capacity = battery_capacity_from_dbus(&map);

    if let Some(v) = map
        .get("battery_cycle_count")
        .and_then(u64_from_value)
        .and_then(|v| u32::try_from(v).ok())
    {
        t.battery_cycle_count = Some(v);
    }

    if let Some(v) = map
        .get("battery_charge_power_w")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.battery_charge_power_w = Some(v as f32);
    }

    if let Some(v) = map
        .get("battery_discharge_power_w")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.battery_discharge_power_w = Some(v as f32);
    }

    t.battery_time_to_empty_s = map.get("battery_time_to_empty_s").and_then(u64_from_value);
    t.battery_time_to_full_s = map.get("battery_time_to_full_s").and_then(u64_from_value);

    // Memory.
    t.mem_total_bytes = map.get("mem_total_bytes").and_then(u64_from_value);
    t.mem_used_bytes = map.get("mem_used_bytes").and_then(u64_from_value);
    if let Some(v) = map
        .get("mem_used_percent")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.mem_used_percent = Some(v as f32);
    }
    t.mem_available_bytes = map.get("mem_available_bytes").and_then(u64_from_value);
    t.mem_free_bytes = map.get("mem_free_bytes").and_then(u64_from_value);
    t.mem_cached_bytes = map.get("mem_cached_bytes").and_then(u64_from_value);
    t.mem_buffers_bytes = map.get("mem_buffers_bytes").and_then(u64_from_value);
    t.mem_shared_bytes = map.get("mem_shared_bytes").and_then(u64_from_value);
    t.mem_anon_bytes = map.get("mem_anon_bytes").and_then(u64_from_value);

    t.swap_total_bytes = map.get("swap_total_bytes").and_then(u64_from_value);
    t.swap_used_bytes = map.get("swap_used_bytes").and_then(u64_from_value);
    t.swap_free_bytes = map.get("swap_free_bytes").and_then(u64_from_value);
    if let Some(v) = map
        .get("swap_in_pages_per_s")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.swap_in_pages_per_s = Some(v as f32);
    }
    if let Some(v) = map
        .get("swap_out_pages_per_s")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.swap_out_pages_per_s = Some(v as f32);
    }
    t.zram_total_bytes = map.get("zram_total_bytes").and_then(u64_from_value);
    t.zram_used_bytes = map.get("zram_used_bytes").and_then(u64_from_value);
    t.zswap_enabled = map
        .get("zswap_enabled")
        .and_then(|v| bool::try_from(v).ok());

    if let Some(v) = map
        .get("psi_mem_some_avg10")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.psi_mem_some_avg10 = Some(v as f32);
    }
    if let Some(v) = map
        .get("psi_mem_some_avg60")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.psi_mem_some_avg60 = Some(v as f32);
    }
    if let Some(v) = map
        .get("psi_mem_some_avg300")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.psi_mem_some_avg300 = Some(v as f32);
    }
    if let Some(v) = map
        .get("psi_mem_full_avg10")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.psi_mem_full_avg10 = Some(v as f32);
    }
    if let Some(v) = map
        .get("psi_mem_full_avg60")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.psi_mem_full_avg60 = Some(v as f32);
    }
    if let Some(v) = map
        .get("psi_mem_full_avg300")
        .and_then(|v| f64::try_from(v).ok())
    {
        t.psi_mem_full_avg300 = Some(v as f32);
    }

    t.mem_active_bytes = map.get("mem_active_bytes").and_then(u64_from_value);
    t.mem_inactive_bytes = map.get("mem_inactive_bytes").and_then(u64_from_value);
    t.mem_dirty_bytes = map.get("mem_dirty_bytes").and_then(u64_from_value);
    t.mem_writeback_bytes = map.get("mem_writeback_bytes").and_then(u64_from_value);
    t.mem_slab_bytes = map.get("mem_slab_bytes").and_then(u64_from_value);
    t.mem_sreclaimable_bytes = map.get("mem_sreclaimable_bytes").and_then(u64_from_value);
    t.mem_sunreclaim_bytes = map.get("mem_sunreclaim_bytes").and_then(u64_from_value);
    t.mem_pagetables_bytes = map.get("mem_pagetables_bytes").and_then(u64_from_value);
    t.mem_kernelstack_bytes = map.get("mem_kernelstack_bytes").and_then(u64_from_value);
    t.mem_mapped_bytes = map.get("mem_mapped_bytes").and_then(u64_from_value);

    if let Some(v) = map
        .get("mem_top_processes")
        .and_then(|v| <&str>::try_from(v).ok())
    {
        t.mem_top_processes = Some(v.to_string());
    }

    if let Some(rows) = map
        .get("mem_top_processes_rows")
        .cloned()
        .and_then(|v| Vec::<HashMap<String, OwnedValue>>::try_from(v).ok())
    {
        let mut out = Vec::new();
        for r in rows {
            let user = r
                .get("user")
                .and_then(|v| <&str>::try_from(v).ok())
                .map(|v| v.to_string());
            let pid = r
                .get("pid")
                .and_then(u64_from_value)
                .and_then(|v| u32::try_from(v).ok());
            let rss_bytes = r.get("rss_bytes").and_then(u64_from_value);
            let swap_bytes = r.get("swap_bytes").and_then(u64_from_value);
            let name = r
                .get("name")
                .and_then(|v| <&str>::try_from(v).ok())
                .map(|v| v.to_string());

            let (Some(user), Some(pid), Some(rss_bytes), Some(swap_bytes), Some(name)) =
                (user, pid, rss_bytes, swap_bytes, name)
            else {
                continue;
            };
            out.push(TopProcessMem {
                user,
                pid,
                rss_bytes,
                swap_bytes,
                name,
            });
        }
        if !out.is_empty() {
            t.mem_top_processes_rows = Some(out);
        }
    }

    t
}

fn bounded_thermal_text(value: String) -> String {
    value.chars().take(256).collect()
}

fn thermal_history_points_from_dbus(row: &HashMap<String, OwnedValue>) -> Vec<HistoryPoint> {
    dbus_decode::bounded_rows(row, "points", 60)
        .unwrap_or_default()
        .iter()
        .filter_map(|point| {
            Some(HistoryPoint {
                timestamp_ms: dbus_decode::unsigned(point, "timestamp_ms")?,
                value: dbus_decode::float(point, "value")
                    .map(|value| value as f32)
                    .filter(|value| value.is_finite()),
                break_before: dbus_decode::boolean(point, "break_before").unwrap_or(false),
            })
        })
        .collect()
}

fn battery_capacity_from_dbus(map: &HashMap<String, OwnedValue>) -> Option<BatteryCapacity> {
    let unit = match dbus_decode::string(map, dbus_keys::telemetry::BATTERY_CAPACITY_UNIT)?.as_str()
    {
        "Wh" => BatteryCapacityUnit::WattHours,
        "mAh" => BatteryCapacityUnit::MilliampHours,
        _ => return None,
    };
    BatteryCapacity::new(
        dbus_decode::float(map, dbus_keys::telemetry::BATTERY_CAPACITY_DESIGN)? as f32,
        dbus_decode::float(map, dbus_keys::telemetry::BATTERY_CAPACITY_FULL)? as f32,
        unit,
    )
}

fn cpu_telemetry_from_dbus(map: HashMap<String, OwnedValue>) -> CpuTelemetry {
    let timestamp_ms = map
        .get("timestamp_ms")
        .and_then(u64_from_value)
        .unwrap_or_default();
    let mut out = CpuTelemetry::empty_now(timestamp_ms);

    out.temp_c = map
        .get("temp_c")
        .and_then(|v| f64::try_from(v).ok())
        .map(|v| v as f32);
    out.usage_percent = map
        .get("usage_percent")
        .and_then(|v| f64::try_from(v).ok())
        .map(|v| v as f32);
    out.avg_freq_mhz = map
        .get("avg_freq_mhz")
        .and_then(|v| f64::try_from(v).ok())
        .map(|v| v as f32);
    out.package_power_w = map
        .get("package_power_w")
        .and_then(|v| f64::try_from(v).ok())
        .map(|v| v as f32);
    out.status = map
        .get("status")
        .and_then(|v| <&str>::try_from(v).ok())
        .map(|v| v.to_string());
    out.turbo_boost_enabled = map
        .get("turbo_boost_enabled")
        .and_then(|v| bool::try_from(v).ok());
    out.governor = map
        .get("governor")
        .and_then(|v| <&str>::try_from(v).ok())
        .map(|v| v.to_string());
    out.epp = map
        .get("epp")
        .and_then(|v| <&str>::try_from(v).ok())
        .map(|v| v.to_string());
    out.min_freq_mhz = map
        .get("min_freq_mhz")
        .and_then(u64_from_value)
        .and_then(|v| u32::try_from(v).ok());
    out.max_freq_mhz = map
        .get("max_freq_mhz")
        .and_then(u64_from_value)
        .and_then(|v| u32::try_from(v).ok());

    if let Some(rows) = map
        .get(dbus_keys::CPU_TELEMETRY_PER_CORE_KEY)
        .cloned()
        .and_then(|v| Vec::<HashMap<String, OwnedValue>>::try_from(v).ok())
    {
        let mut per_core = Vec::with_capacity(rows.len());
        for row in rows {
            let logical_cpu_id = row
                .get(dbus_keys::CPU_LOGICAL_CPU_ID_KEY)
                .or_else(|| row.get(dbus_keys::CPU_CORE_ID_COMPAT_KEY))
                .and_then(u64_from_value)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or_default();
            per_core.push(rog_core::CpuCoreTelemetry {
                logical_cpu_id,
                physical_core_index: row
                    .get(dbus_keys::CPU_PHYSICAL_CORE_INDEX_KEY)
                    .and_then(u64_from_value)
                    .and_then(|v| u32::try_from(v).ok()),
                policy_id: row
                    .get(dbus_keys::CPU_POLICY_ID_KEY)
                    .and_then(u64_from_value)
                    .and_then(|v| u32::try_from(v).ok()),
                thread_index: row
                    .get(dbus_keys::CPU_THREAD_INDEX_KEY)
                    .and_then(u64_from_value)
                    .and_then(|v| u32::try_from(v).ok()),
                thread_count: row
                    .get(dbus_keys::CPU_THREAD_COUNT_KEY)
                    .and_then(u64_from_value)
                    .and_then(|v| u32::try_from(v).ok()),
                usage_percent: row
                    .get("usage_percent")
                    .and_then(|v| f64::try_from(v).ok())
                    .map(|v| v as f32),
                current_freq_mhz: row
                    .get("current_freq_mhz")
                    .and_then(u64_from_value)
                    .and_then(|v| u32::try_from(v).ok()),
                min_freq_mhz: row
                    .get("min_freq_mhz")
                    .and_then(u64_from_value)
                    .and_then(|v| u32::try_from(v).ok()),
                max_freq_mhz: row
                    .get("max_freq_mhz")
                    .and_then(u64_from_value)
                    .and_then(|v| u32::try_from(v).ok()),
                online: row
                    .get("online")
                    .and_then(|v| bool::try_from(v).ok())
                    .unwrap_or(true),
            });
        }
        out.per_core = per_core;
    }

    out
}

fn u64_from_value(v: &OwnedValue) -> Option<u64> {
    dbus_decode::unsigned_value(v)
}

fn format_duration_short(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

fn format_bytes_gib_opt(bytes: Option<u64>) -> String {
    let Some(bytes) = bytes else {
        return "(n/a)".to_string();
    };
    let gib = (bytes as f64) / (1024.0 * 1024.0 * 1024.0);
    format!("{gib:.1} GiB")
}

fn format_bytes_mib_opt(bytes: Option<u64>) -> String {
    let Some(bytes) = bytes else {
        return "(n/a)".to_string();
    };
    let mib = (bytes as f64) / (1024.0 * 1024.0);
    format!("{mib:.0} MiB")
}

fn format_used_ram(used_bytes: Option<u64>, used_percent: Option<f32>) -> String {
    match (used_bytes, used_percent) {
        (Some(b), Some(p)) => {
            let gib = (b as f64) / (1024.0 * 1024.0 * 1024.0);
            format!("{gib:.1} GiB ({p:.0}%)")
        }
        (Some(b), None) => format_bytes_gib_opt(Some(b)),
        _ => "(n/a)".to_string(),
    }
}

fn format_rate_pages_opt(rate: Option<f32>) -> String {
    let Some(rate) = rate else {
        return "(n/a)".to_string();
    };
    if !rate.is_finite() {
        return "(n/a)".to_string();
    }
    format!("{rate:.0} pages/s")
}

fn format_zram_opt(used_bytes: Option<u64>, total_bytes: Option<u64>) -> String {
    match (used_bytes, total_bytes) {
        (Some(used), Some(total)) if total > 0 => {
            let used_gib = (used as f64) / (1024.0 * 1024.0 * 1024.0);
            let total_gib = (total as f64) / (1024.0 * 1024.0 * 1024.0);
            let pct = (used as f64) / (total as f64) * 100.0;
            format!("{used_gib:.1}/{total_gib:.1} GiB ({pct:.0}%)")
        }
        (Some(used), _) => format_bytes_gib_opt(Some(used)),
        _ => "(n/a)".to_string(),
    }
}

fn format_bool_opt(v: Option<bool>) -> String {
    match v {
        Some(true) => "Yes".to_string(),
        Some(false) => "No".to_string(),
        None => "(n/a)".to_string(),
    }
}

fn format_psi_opt(avg10: Option<f32>, avg60: Option<f32>, avg300: Option<f32>) -> String {
    match (avg10, avg60, avg300) {
        (Some(a10), Some(a60), Some(a300)) => format!("{a10:.2} / {a60:.2} / {a300:.2}"),
        _ => "(n/a)".to_string(),
    }
}

fn format_bytes_human(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if b >= 10.0 * GIB {
        format!("{:.0} GiB", b / GIB)
    } else if b >= GIB {
        format!("{:.1} GiB", b / GIB)
    } else if b >= 10.0 * MIB {
        format!("{:.0} MiB", b / MIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= 10.0 * KIB {
        format!("{:.0} KiB", b / KIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn format_top_processes_text(rows: &[TopProcessMem]) -> String {
    let mut out = String::new();
    out.push_str("PROCESS             RSS       SWAP     PID USER\n");
    out.push_str("------------------------------------------------\n");
    for p in rows {
        out.push_str(&format!(
            "{name:<18} {rss:>9} {swap:>9} {pid:>7} {user}\n",
            name = p.name,
            rss = format_bytes_human(p.rss_bytes),
            swap = format_bytes_human(p.swap_bytes),
            pid = p.pid,
            user = p.user,
        ));
    }
    out
}

fn format_cpu_thread_position(thread_index: Option<u32>, thread_count: Option<u32>) -> String {
    match (thread_index, thread_count) {
        (Some(index), Some(count)) if count > 0 => format!("{index}/{count}"),
        _ => "-".to_string(),
    }
}

fn format_cpu_toggle_summary(
    physical_core_index: Option<u32>,
    thread_index: Option<u32>,
    thread_count: Option<u32>,
) -> String {
    let mut parts = Vec::new();
    if let Some(physical_core_index) = physical_core_index {
        parts.push(format!("physical core {physical_core_index}"));
    }
    let thread_label = format_cpu_thread_position(thread_index, thread_count);
    if thread_label != "-" {
        parts.push(format!("thread {thread_label}"));
    }
    if parts.is_empty() {
        "topology unavailable".to_string()
    } else {
        parts.join(" · ")
    }
}

fn warning_detail<'a>(warnings: &'a [String], prefix: &str) -> Option<&'a str> {
    warnings
        .iter()
        .find_map(|warning| warning.strip_prefix(prefix).map(str::trim))
}

fn feature_status_label(status: FeatureAccessState) -> &'static str {
    match status.contract_status() {
        ContractStatus::Available => "Available",
        ContractStatus::Unsupported => "Not supported on this machine",
        ContractStatus::MissingDependency => "Missing required service",
        ContractStatus::PermissionDenied => "Permission denied",
        ContractStatus::TransientFailure => "Temporarily unavailable",
        ContractStatus::ReadOnly => "Read-only",
        ContractStatus::Unavailable => "Unavailable",
        ContractStatus::Unknown => "Checking support",
    }
}

fn feature_control_subtitle(access: &FeatureAvailability, available_text: &str) -> String {
    if access.is_available() {
        available_text.to_string()
    } else if access.reason.is_empty() {
        feature_status_label(access.status).to_string()
    } else {
        access.reason.clone()
    }
}

fn dashboard_control_subtitle(access: &FeatureAvailability, available_text: &str) -> String {
    if access.status == FeatureAccessState::MissingBackend {
        "Unavailable · review Setup & Access".to_string()
    } else {
        feature_control_subtitle(access, available_text)
    }
}

fn feature_value_label(access: &FeatureAvailability) -> String {
    match access.status {
        FeatureAccessState::Available => "Available".to_string(),
        FeatureAccessState::Unsupported => "Not supported".to_string(),
        FeatureAccessState::MissingBackend => {
            let reason = access.reason.to_ascii_lowercase();
            if reason.contains("asusd") {
                "Missing asusd".to_string()
            } else if reason.contains("supergfxd") {
                "Missing supergfxd".to_string()
            } else {
                "Missing backend".to_string()
            }
        }
        FeatureAccessState::PermissionDenied => "Read-only".to_string(),
        FeatureAccessState::TemporarilyUnavailable => "Temporarily unavailable".to_string(),
        FeatureAccessState::Unknown => "Checking support".to_string(),
    }
}

fn feature_state_value(
    current: Option<&str>,
    access: &FeatureAvailability,
    read_warning: Option<&str>,
) -> String {
    if let Some(current) = current {
        current.to_string()
    } else if read_warning.is_some() {
        "Temporarily unavailable".to_string()
    } else if access.is_available() {
        "Waiting for current value".to_string()
    } else {
        feature_value_label(access)
    }
}

fn lighting_placeholder_value(access: &FeatureAvailability) -> String {
    feature_state_value(None, access, None)
}

fn lighting_backend_label(lighting: &LightingInfo) -> String {
    let backend_value = if is_placeholder_text(&lighting.backend_kind) {
        &lighting.backend
    } else {
        &lighting.backend_kind
    };
    let backend = if is_placeholder_text(backend_value) {
        "Detected lighting backend".to_string()
    } else {
        match normalize_label(backend_value).as_str() {
            "sysfsled" => "Sysfs keyboard brightness".to_string(),
            "asusdaura" => "Verified asusd Aura".to_string(),
            "nativeaurahid" => "Verified native ASUS Aura HID".to_string(),
            "none" => "No lighting backend".to_string(),
            _ => backend_value.clone(),
        }
    };
    backend
}

fn lighting_device_title(lighting: &LightingInfo) -> String {
    if is_placeholder_text(&lighting.device)
        || lighting.device.eq_ignore_ascii_case("unknown device")
    {
        if normalize_label(&lighting.backend_kind) == "sysfsled" {
            "Keyboard Backlight".to_string()
        } else {
            "Lighting Device".to_string()
        }
    } else {
        lighting.device.clone()
    }
}

fn lighting_device_label(lighting: &LightingInfo) -> String {
    lighting_device_title(lighting)
}

fn lighting_preview_caption(lighting: &LightingInfo) -> String {
    if native_rgb_write_blocked(lighting) {
        return "Local preview only. Native RGB writes are disabled pending physical hardware validation."
            .to_string();
    }
    if lighting.supports_per_key {
        "Per-key RGB is reported. The preview shows the staged target colour, not an editable key map."
            .to_string()
    } else if lighting.supports_argb || lighting.supports_zones {
        let zone = lighting.active_zone.as_deref().unwrap_or("reported zone");
        format!("Multi-zone/addressable RGB is reported. Previewing staged colour for {zone}.")
    } else if lighting.supports_rgb {
        "Single-target RGB: the selected colour applies to the entire keyboard target.".to_string()
    } else {
        "Brightness-only keyboard backlight. RGB and ARGB controls were not reported.".to_string()
    }
}

fn lighting_topology_capability_text(lighting: &LightingInfo, argb: bool) -> String {
    let supported = if argb {
        lighting.supports_argb || lighting.supports_zones
    } else {
        lighting.supports_per_key
    };
    if supported {
        "Supported by the active backend".to_string()
    } else if lighting.backend_kind == "native-aura-hid" {
        if argb {
            "Not supported by this G615JMR single-zone backend".to_string()
        } else {
            "Per-key RGB is not supported by this backend".to_string()
        }
    } else {
        "Not reported by the active backend".to_string()
    }
}

fn lighting_mode_supports_secondary_colour(mode: &str) -> bool {
    normalize_label(mode) == "breathe"
}

fn lighting_mode_supports_primary_colour(mode: &str) -> bool {
    matches!(
        normalize_label(mode).as_str(),
        "static"
            | "breathe"
            | "star"
            | "highlight"
            | "laser"
            | "ripple"
            | "pulse"
            | "comet"
            | "flash"
    )
}

fn lighting_mode_supports_speed(mode: &str) -> bool {
    matches!(
        normalize_label(mode).as_str(),
        "breathe" | "rainbowcycle" | "rainbowwave" | "pulse"
    )
}

fn lighting_mode_supports_direction(mode: &str) -> bool {
    normalize_label(mode) == "rainbowwave"
}

fn select_combo_value(combo: &gtk::ComboBoxText, values: &[String], current: Option<&str>) {
    let selected = current
        .and_then(|current| {
            values
                .iter()
                .find(|value| value.eq_ignore_ascii_case(current))
        })
        .or_else(|| values.first());
    combo.set_active_id(selected.map(String::as_str));
}

#[allow(clippy::too_many_arguments)]
fn set_lighting_controls_from_draft(
    draft: &LightingDraft,
    brightness: &gtk::Scale,
    mode: &gtk::ComboBoxText,
    primary_button: &gtk::ColorButton,
    secondary_button: &gtk::ColorButton,
    primary_hex: &gtk::Entry,
    secondary_hex: &gtk::Entry,
    speed: &gtk::ComboBoxText,
    direction: &gtk::ComboBoxText,
    zone: &gtk::ComboBoxText,
) {
    brightness.set_value(draft.brightness as f64);
    mode.set_active_id(Some(&draft.mode));
    primary_hex.set_text(&draft.rgb_hex);
    secondary_hex.set_text(&draft.secondary_rgb_hex);
    primary_hex.remove_css_class("error");
    secondary_hex.remove_css_class("error");
    if let Some(rgba) = rgb_hex_to_rgba(&draft.rgb_hex) {
        primary_button.set_rgba(&rgba);
    }
    if let Some(rgba) = rgb_hex_to_rgba(&draft.secondary_rgb_hex) {
        secondary_button.set_rgba(&rgba);
    }
    speed.set_active_id(draft.speed.as_deref());
    direction.set_active_id(draft.direction.as_deref());
    zone.set_active_id(draft.zone.as_deref());
}

fn lighting_draft_summary(draft: Option<&LightingDraft>) -> String {
    let Some(draft) = draft else {
        return "Not reported".to_string();
    };
    let mut parts = vec![draft.mode.clone()];
    if lighting_mode_supports_primary_colour(&draft.mode) {
        parts.push(draft.rgb_hex.clone());
    }
    if lighting_mode_supports_secondary_colour(&draft.mode) {
        parts.push(format!("+ {}", draft.secondary_rgb_hex));
    }
    if lighting_mode_supports_speed(&draft.mode) {
        if let Some(speed) = &draft.speed {
            parts.push(speed.clone());
        }
    }
    if lighting_mode_supports_direction(&draft.mode) {
        if let Some(direction) = &draft.direction {
            parts.push(direction.clone());
        }
    }
    parts.push(format!("Brightness {}", draft.brightness));
    parts.join(" / ")
}

fn lighting_quick_colour_button(name: &str, hex: &str) -> gtk::Button {
    let area = gtk::DrawingArea::new();
    area.set_content_width(22);
    area.set_content_height(22);
    let colour = rgb_hex_to_rgba(hex).unwrap_or_else(|| gdk::RGBA::new(1.0, 1.0, 1.0, 1.0));
    area.set_draw_func(move |_, ctx, width, height| {
        let radius = f64::from(width.min(height)) / 2.0 - 1.0;
        ctx.arc(
            f64::from(width) / 2.0,
            f64::from(height) / 2.0,
            radius,
            0.0,
            std::f64::consts::TAU,
        );
        ctx.set_source_rgba(
            f64::from(colour.red()),
            f64::from(colour.green()),
            f64::from(colour.blue()),
            1.0,
        );
        let _ = ctx.fill_preserve();
        ctx.set_source_rgba(1.0, 1.0, 1.0, 0.28);
        ctx.set_line_width(1.0);
        let _ = ctx.stroke();
    });
    let button = gtk::Button::builder()
        .child(&area)
        .tooltip_text(name)
        .build();
    button.add_css_class("lighting-swatch");
    button
}

fn lighting_readiness_message(lighting: &LightingInfo) -> String {
    if native_rgb_write_blocked(lighting) {
        return "Native RGB control is unavailable pending physical hardware validation."
            .to_string();
    }
    if lighting.direct_writable {
        return "Lighting controls are available".to_string();
    }
    if !lighting.privileged_helper_installed {
        "Privileged lighting helper is not installed".to_string()
    } else if !lighting.privileged_helper_reachable {
        "Privileged lighting service is not reachable".to_string()
    } else if !lighting.privileged_helper_compatible {
        "Privileged lighting service is incompatible".to_string()
    } else if !lighting.polkit_available {
        "PolicyKit authorization service is unavailable".to_string()
    } else if !lighting.privileged_lighting_category_available {
        "Privileged helper does not expose lighting control".to_string()
    } else if !lighting.write_path_ready {
        "Aura keyboard write path is not ready".to_string()
    } else {
        lighting.unavailable_reason.clone().unwrap_or_else(|| {
            "Lighting telemetry is available, but controls are read-only".to_string()
        })
    }
}

fn friendly_lighting_error(error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    if lower.contains("cancel") {
        "Administrator authorization was cancelled; no lighting change was confirmed.".to_string()
    } else if lower.contains("denied") || lower.contains("not authorized") {
        "Administrator authorization was denied; no lighting change was confirmed.".to_string()
    } else if lower.contains("disappear") || lower.contains("no longer present") {
        "The lighting backend disappeared before the change could be confirmed.".to_string()
    } else if lower.contains("unknown mode") || lower.contains("not supported") {
        "This lighting effect is not supported by the detected keyboard.".to_string()
    } else if lower.contains("open") && (lower.contains("aura") || lower.contains("device")) {
        "The Aura keyboard device could not be opened.".to_string()
    } else if lower.contains("dbus") || lower.contains("service") || lower.contains("daemon") {
        "RGB control service is unavailable.".to_string()
    } else {
        "Keyboard lighting could not be updated.".to_string()
    }
}

fn draw_keyboard_lighting_preview(
    ctx: &gtk::cairo::Context,
    width: i32,
    height: i32,
    draft: Option<&LightingDraft>,
) {
    let width = f64::from(width);
    let height = f64::from(height);
    let margin = 12.0;
    let keyboard_width = (width - margin * 2.0).max(1.0);
    let keyboard_height = (height - margin * 2.0).max(1.0);
    rounded_rectangle(ctx, margin, margin, keyboard_width, keyboard_height, 12.0);
    ctx.set_source_rgba(0.055, 0.065, 0.085, 1.0);
    let _ = ctx.fill();

    const KEY_ROWS: &[&[f64]] = &[
        &[
            1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.0,
        ],
        &[
            1.5, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.0,
        ],
        &[1.8, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.2],
        &[2.3, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.7],
        &[1.2, 1.2, 1.2, 6.2, 1.2, 1.2, 1.2],
    ];
    let gap = 5.0;
    let inner_width = keyboard_width - gap * 2.0;
    let key_height =
        (keyboard_height - gap * (KEY_ROWS.len() as f64 + 1.0)) / KEY_ROWS.len() as f64;
    let mode = draft
        .map(|draft| normalize_label(&draft.mode))
        .unwrap_or_default();
    let primary = draft
        .and_then(|draft| rgb_hex_to_rgba(&draft.rgb_hex))
        .unwrap_or_else(|| gdk::RGBA::new(0.28, 0.31, 0.36, 1.0));
    let secondary = draft
        .and_then(|draft| rgb_hex_to_rgba(&draft.secondary_rgb_hex))
        .unwrap_or(primary);
    for (row_index, row) in KEY_ROWS.iter().enumerate() {
        let units: f64 = row.iter().sum();
        let unit_width = (inner_width - gap * (row.len().saturating_sub(1) as f64)) / units;
        let y = margin + gap + row_index as f64 * (key_height + gap);
        let mut x = margin + gap;
        for (key_index, key_units) in row.iter().enumerate() {
            let key_width = unit_width * key_units;
            let colour = if mode == "rainbowcycle" || mode == "rainbowwave" {
                rainbow_rgba((key_index as f64 / row.len() as f64 + row_index as f64 * 0.08) % 1.0)
            } else if mode == "breathe" && (key_index + row_index) % 2 == 1 {
                secondary
            } else {
                primary
            };
            rounded_rectangle(
                ctx,
                x - 1.5,
                y - 1.5,
                key_width + 3.0,
                key_height + 3.0,
                5.0,
            );
            ctx.set_source_rgba(
                f64::from(colour.red()),
                f64::from(colour.green()),
                f64::from(colour.blue()),
                0.14,
            );
            let _ = ctx.fill();
            rounded_rectangle(ctx, x, y, key_width, key_height, 4.0);
            ctx.set_source_rgba(
                f64::from(colour.red()),
                f64::from(colour.green()),
                f64::from(colour.blue()),
                0.82,
            );
            let _ = ctx.fill_preserve();
            ctx.set_source_rgba(1.0, 1.0, 1.0, 0.16);
            ctx.set_line_width(0.8);
            let _ = ctx.stroke();
            x += key_width + gap;
        }
    }
}

fn rounded_rectangle(
    ctx: &gtk::cairo::Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
) {
    let radius = radius.min(width / 2.0).min(height / 2.0);
    ctx.new_sub_path();
    ctx.arc(
        x + width - radius,
        y + radius,
        radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    ctx.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    ctx.arc(
        x + radius,
        y + height - radius,
        radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    ctx.arc(
        x + radius,
        y + radius,
        radius,
        std::f64::consts::PI,
        std::f64::consts::PI * 1.5,
    );
    ctx.close_path();
}

fn rainbow_rgba(position: f64) -> gdk::RGBA {
    let h = position * 6.0;
    let x = 1.0 - ((h % 2.0) - 1.0).abs();
    let (r, g, b) = match h as u8 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    gdk::RGBA::new(r as f32, g as f32, b as f32, 1.0)
}

fn lighting_current_label(lighting: &LightingInfo) -> String {
    if lighting.max_brightness == 0 {
        "Brightness not reported".to_string()
    } else {
        format!("{}/{}", lighting.brightness, lighting.max_brightness)
    }
}

fn lighting_mode_label(lighting: &LightingInfo) -> String {
    if is_placeholder_text(&lighting.mode) {
        "Current mode not reported".to_string()
    } else {
        lighting.mode.clone()
    }
}

fn lighting_rgb_current_label(lighting: &LightingInfo) -> String {
    if lighting.supports_rgb {
        lighting
            .rgb_hex
            .clone()
            .unwrap_or_else(|| "Current RGB colour not reported".to_string())
    } else if lighting.backend.eq_ignore_ascii_case("sysfs-led") {
        "Unsupported by sysfs brightness backend".to_string()
    } else if lighting.status == "rgb_not_exposed" {
        "Not exposed by asusd".to_string()
    } else {
        "Unsupported by current backend".to_string()
    }
}

fn lighting_availability_label(
    lighting: Option<&LightingInfo>,
    access: &FeatureAvailability,
) -> String {
    if let Some(lighting) = lighting {
        if let Some(summary) = lighting.diagnostics_summary.as_deref() {
            if !summary.trim().is_empty() && lighting.last_error.is_none() {
                return summary.to_string();
            }
        }
        if let Some(error) = &lighting.last_error {
            return format!("backend_error ({error})");
        }
        return match lighting.status.as_str() {
            "available" => "available".to_string(),
            "rgb_not_exposed" => "available (RGB colour is not exposed by asusd)".to_string(),
            "rgb_read_only" => "available (RGB colour is read-only)".to_string(),
            "rgb_unsupported" => "available (brightness-only sysfs fallback)".to_string(),
            "aura_backend_error" | "backend_error" => "temporarily_unavailable".to_string(),
            other if !other.is_empty() => other.to_string(),
            _ => feature_value_label(access),
        };
    }

    feature_value_label(access)
}

fn lighting_brightness_subtitle(
    lighting: Option<&LightingInfo>,
    access: &FeatureAvailability,
) -> String {
    if let Some(lighting) = lighting {
        if lighting.authorization_required {
            "Administrator access required to change keyboard lighting. Authentication starts only when Apply is used."
                .to_string()
        } else if lighting.can_set {
            format!(
                "Current: {}. Drag to stage a change.",
                lighting_current_label(lighting)
            )
        } else {
            feature_control_subtitle(access, "Adjust brightness")
        }
    } else {
        feature_control_subtitle(access, "Adjust brightness")
    }
}

fn lighting_mode_subtitle(lighting: Option<&LightingInfo>, access: &FeatureAvailability) -> String {
    if let Some(lighting) = lighting {
        if native_rgb_validation_required(lighting) {
            "Native Aura effects remain blocked until this exact hardware has approved physical validation."
                .to_string()
        } else if lighting.can_set {
            let supported_modes = if lighting.supported_modes.is_empty() {
                "Off, Static".to_string()
            } else {
                lighting.supported_modes.join(", ")
            };
            format!(
                "Current: {}. Supported by this backend: {}.",
                lighting_mode_label(lighting),
                supported_modes
            )
        } else {
            feature_control_subtitle(access, "Choose a lighting mode and apply")
        }
    } else {
        feature_control_subtitle(access, "Choose a lighting mode and apply")
    }
}

fn lighting_apply_subtitle(
    lighting: Option<&LightingInfo>,
    access: &FeatureAvailability,
) -> String {
    if matches!(lighting, Some(lighting) if lighting.authorization_required) {
        "Apply the staged brightness and open the normal administrator authorization flow."
            .to_string()
    } else if matches!(lighting, Some(lighting) if lighting.can_set) {
        "Apply the staged lighting change.".to_string()
    } else {
        feature_control_subtitle(access, "Apply the staged lighting change.")
    }
}

fn lighting_rgb_subtitle(lighting: Option<&LightingInfo>, access: &FeatureAvailability) -> String {
    if let Some(lighting) = lighting {
        if lighting_rgb_hardware_supported(lighting) {
            if native_rgb_validation_required(lighting) {
                "RGB hardware is detected, but native RGB writes require approved physical validation for this exact hardware."
                    .to_string()
            } else if lighting.can_set {
                "Choose an RGB colour to stage and apply.".to_string()
            } else if let Some(warning) = lighting.permission_warning.as_deref() {
                warning.to_string()
            } else if access.reason.is_empty() {
                "RGB colour is available, but writes are blocked for the current user.".to_string()
            } else {
                access.reason.clone()
            }
        } else {
            if lighting.backend.eq_ignore_ascii_case("sysfs-led") {
                lighting.fallback_reason.clone().unwrap_or_else(|| {
                    "RGB colour requires ASUS Aura support. Current backend only supports keyboard brightness."
                        .to_string()
                })
            } else if lighting.status == "rgb_not_exposed" {
                "asusd is available, but it does not expose a writable Aura RGB colour control."
                    .to_string()
            } else if let Some(error) = lighting.last_error.as_deref() {
                format!("RGB colour is blocked by a backend error: {error}")
            } else if let Some(reason) = lighting.unavailable_reason.as_deref() {
                reason.to_string()
            } else {
                "RGB colour is not supported by the current lighting backend.".to_string()
            }
        }
    } else {
        match access.status {
            FeatureAccessState::MissingBackend => {
                "No lighting backend is available right now.".to_string()
            }
            FeatureAccessState::PermissionDenied => {
                if access.reason.is_empty() {
                    "Lighting is detected, but writes are blocked for the current user."
                        .to_string()
                } else {
                    access.reason.clone()
                }
            }
            FeatureAccessState::TemporarilyUnavailable => {
                "Lighting backend is temporarily unavailable. RGB colour cannot be changed right now."
                    .to_string()
            }
            FeatureAccessState::Unsupported => {
                "Keyboard lighting is not supported on this machine.".to_string()
            }
            FeatureAccessState::Available => {
                "Waiting for lighting backend details before enabling RGB colour."
                    .to_string()
            }
            FeatureAccessState::Unknown => {
                "Checking whether RGB colour control is available.".to_string()
            }
        }
    }
}

fn lighting_last_action_text(
    lighting: Option<&LightingInfo>,
    access: &FeatureAvailability,
) -> String {
    if let Some(lighting) = lighting {
        if let Some(outcome) = lighting.apply_outcome.as_deref() {
            return match outcome {
                "verified" => "Applied and verified by hardware readback.".to_string(),
                "accepted_no_readback" => {
                    "Applied; this backend does not provide reliable readback.".to_string()
                }
                value if value.starts_with("failed:") => {
                    friendly_lighting_error(value.trim_start_matches("failed:").trim())
                }
                value => value.to_string(),
            };
        }
        if lighting.can_set {
            "No lighting change applied yet.".to_string()
        } else if access.reason.is_empty() {
            "Lighting is detected, but writes are blocked for the current user.".to_string()
        } else {
            access.reason.clone()
        }
    } else if access.reason.is_empty() {
        feature_status_label(access.status).to_string()
    } else {
        access.reason.clone()
    }
}

fn combined_asusd_issue(caps: &DeviceCaps) -> Option<String> {
    let profile = &caps.profile_access;
    let charge = &caps.charge_limit_access;
    if profile.status != charge.status || profile.is_available() || charge.is_available() {
        return None;
    }

    match profile.status {
        FeatureAccessState::MissingBackend => Some(
            "Install and start asusd to enable performance profiles and charge-limit control."
                .to_string(),
        ),
        FeatureAccessState::Unsupported => Some(
            "This machine does not expose ASUS performance profiles or charge-limit control."
                .to_string(),
        ),
        FeatureAccessState::TemporarilyUnavailable => Some(
            "asusd is present, but profile and charge-limit support are temporarily unavailable."
                .to_string(),
        ),
        _ => None,
    }
}

fn support_messages(caps: &DeviceCaps, cpu_caps: &CpuCaps) -> Vec<String> {
    let mut messages = Vec::new();

    if let Some(message) = combined_asusd_issue(caps) {
        messages.push(message);
    } else {
        if !caps.profile_access.is_available() {
            messages.push(caps.profile_access.reason.clone());
        }
        if !caps.charge_limit_access.is_available() {
            messages.push(caps.charge_limit_access.reason.clone());
        }
    }

    if !caps.gpu_mode_access.is_available() {
        messages.push(caps.gpu_mode_access.reason.clone());
    }

    if caps.kbd_backlight_access.status == FeatureAccessState::PermissionDenied {
        messages.push(caps.kbd_backlight_access.reason.clone());
    }

    if cpu_caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::AuthorizationRequired)
    {
        messages.push(
            "Administrator access is required for some CPU controls. Authentication starts only when Apply is used."
                .to_string(),
        );
    } else if cpu_caps.control_access.iter().any(|control| {
        matches!(
            control.status,
            CpuAccessState::PermissionDenied | CpuAccessState::AuthorizationDenied
        )
    }) {
        messages.push("A CPU write was denied. Telemetry remains available.".to_string());
    } else if cpu_caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::HelperMissing)
    {
        messages.push("Some supported CPU controls need the privileged helper.".to_string());
    } else if cpu_caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::MissingBackend)
    {
        messages.push("Some CPU controls are unsupported by the current backend.".to_string());
    } else if cpu_caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::TemporarilyUnavailable)
    {
        messages.push("Some CPU controls are temporarily unavailable right now.".to_string());
    }

    messages.retain(|message| !message.trim().is_empty());
    messages
}

fn gpu_status_summary(caps: &DeviceCaps, warnings: &[String]) -> String {
    if let Some(detail) = warning_detail(warnings, "GPU switch hint: ") {
        return detail.to_string();
    }
    if let Some(_detail) = warning_detail(warnings, "GPU mode read failed: ") {
        return "GPU mode is detected, but the current value could not be read right now."
            .to_string();
    }
    if let Some(_detail) = warning_detail(warnings, "profile read failed: ") {
        return "Performance profile support is detected, but the current value could not be read right now."
            .to_string();
    }
    if !caps.profile_access.is_available() {
        return caps.profile_access.reason.clone();
    }
    if !caps.gpu_mode_access.is_available() {
        return caps.gpu_mode_access.reason.clone();
    }
    if !caps.gpu_switch_hint.trim().is_empty()
        && !matches!(
            caps.gpu_switch_state,
            GpuSwitchState::Ready | GpuSwitchState::Unknown
        )
    {
        return caps.gpu_switch_hint.clone();
    }
    "Ready".to_string()
}

fn gpu_switch_hint_text(caps: &DeviceCaps, warnings: &[String]) -> String {
    if let Some(detail) = warning_detail(warnings, "GPU switch hint: ") {
        detail.to_string()
    } else if !caps.gpu_switch_hint.trim().is_empty()
        && !matches!(
            caps.gpu_switch_state,
            GpuSwitchState::Ready | GpuSwitchState::Unknown
        )
    {
        caps.gpu_switch_hint.clone()
    } else if !caps.gpu_mode_access.is_available() {
        caps.gpu_mode_access.reason.clone()
    } else if caps.requires_logout_for_gpu_switch {
        "Logout will be required to complete the GPU transition.".to_string()
    } else if caps.requires_reboot_for_gpu_switch {
        "supergfxd reports that this configuration may require a reboot after switching."
            .to_string()
    } else {
        "supergfxd controls switch safety. Close applications using the discrete GPU if the external service asks, then follow any logout or reboot instruction.".to_string()
    }
}

fn troubleshooting_summary_text(
    caps: &DeviceCaps,
    cpu_caps: &CpuCaps,
    warnings: &[String],
) -> String {
    let mut lines = Vec::new();
    lines.push("Troubleshooting Summary".to_string());
    lines.push("=======================".to_string());

    let mut issues = Vec::new();
    for (label, access) in [
        ("Performance Profile", &caps.profile_access),
        ("Charge Limit", &caps.charge_limit_access),
        ("GPU Mode", &caps.gpu_mode_access),
        ("Keyboard Lighting", &caps.kbd_backlight_access),
    ] {
        if !access.is_available() && access.status != FeatureAccessState::Unknown {
            issues.push(format!(
                "{label}: {} ({})",
                access.status.as_str(),
                access.reason
            ));
        }
    }

    if cpu_caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::AuthorizationRequired)
    {
        issues.push(
            "CPU Writes: authorization_required (Use Apply to request administrator access.)"
                .to_string(),
        );
    } else if cpu_caps.control_access.iter().any(|control| {
        matches!(
            control.status,
            CpuAccessState::PermissionDenied | CpuAccessState::AuthorizationDenied
        )
    }) {
        issues.push("CPU Writes: authorization_denied (Telemetry remains available.)".to_string());
    } else if cpu_caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::MissingBackend)
    {
        issues.push(
            "CPU Writes: missing_backend (Some CPU controls are not available through the current backend.)"
                .to_string(),
        );
    } else if cpu_caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::TemporarilyUnavailable)
    {
        issues.push(
            "CPU Writes: temporarily_unavailable (Some CPU controls could not be confirmed right now.)"
                .to_string(),
        );
    }

    if let Some(_detail) = warning_detail(warnings, "profile read failed: ") {
        issues.push(
            "Profile state: temporarily_unavailable (The current ASUS profile could not be read right now.)"
                .to_string(),
        );
    }
    if let Some(_detail) = warning_detail(warnings, "GPU mode read failed: ") {
        issues.push(
            "GPU mode state: temporarily_unavailable (The current GPU mode could not be read right now.)"
                .to_string(),
        );
    }
    if let Some(detail) = warning_detail(warnings, "GPU switch hint: ") {
        issues.push(format!("GPU switch status: {detail}"));
    }

    if issues.is_empty() {
        lines.push("No blocking service or permission issues detected.".to_string());
    } else {
        for issue in issues {
            lines.push(format!("- {issue}"));
        }
    }

    lines.join("\n")
}

fn friendly_action_error(error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    if lower.contains("authentication was cancelled") || lower.contains("authorization cancelled") {
        "Authentication was cancelled. No changes were applied; telemetry remains available."
            .to_string()
    } else if lower.contains("keyboard lighting")
        && (lower.contains("authorization was denied") || lower.contains("not_authorized"))
    {
        "Administrator authorization was denied. Keyboard brightness remains readable.".to_string()
    } else if lower.contains("privileged lighting helper is unavailable") {
        "ROG Helper privileged service is not installed or is unavailable. Keyboard brightness remains readable."
            .to_string()
    } else if lower.contains("fan control")
        && (lower.contains("authorization was denied") || lower.contains("not_authorized"))
    {
        "Administrator authorization was denied. Fan telemetry is still available.".to_string()
    } else if lower.contains("privileged fan helper is unavailable") {
        "ROG Helper privileged service is not installed or is unavailable. Fan telemetry is still available."
            .to_string()
    } else if lower.contains("battery control")
        && (lower.contains("authorization was denied") || lower.contains("not_authorized"))
    {
        "Administrator authorization was denied. Battery telemetry remains available.".to_string()
    } else if lower.contains("privileged battery helper is unavailable") {
        "ROG Helper privileged service is not installed or is unavailable. Battery telemetry remains available."
            .to_string()
    } else if lower.contains("not_authorized") || lower.contains("authorization was denied") {
        "Administrator authorization was denied. CPU telemetry is still available.".to_string()
    } else if lower.contains("privileged cpu helper is unavailable") {
        "ROG Helper privileged service is not installed or is unavailable. CPU telemetry is still available."
            .to_string()
    } else if lower.contains("profile control requires asusd") {
        "Performance profiles require asusd. Install or start asusd, then retry.".to_string()
    } else if lower.contains("battery limit control requires asusd") {
        "Charge-limit control requires asusd. Install or start asusd, then retry.".to_string()
    } else if lower.contains("gpu mode control requires supergfxd") {
        "GPU mode switching requires supergfxd. Install or start supergfxd, then retry.".to_string()
    } else if lower.contains("set supergfx mode")
        && (lower.contains("accessdenied")
            || lower.contains("access denied")
            || lower.contains("notauthorized")
            || lower.contains("not authorized"))
    {
        "supergfxd or its system policy denied the GPU mode switch. Root access to ROG Helper is not a fallback; review the external service authorization.".to_string()
    } else if lower.contains("logout required") && lower.contains("gpu switch") {
        "Logout is required to complete the pending GPU switch. Another switch is unavailable until that transition completes."
            .to_string()
    } else if lower.contains("reboot required") && lower.contains("gpu switch") {
        "A reboot is required to complete the pending GPU switch. Another switch is unavailable until that transition completes."
            .to_string()
    } else if lower.contains("pending gpu")
        || lower.contains("gpu is busy")
        || lower.contains("gpu is in use")
    {
        "supergfxd reports that the GPU transition cannot proceed yet. Close applications using the discrete GPU and follow any logout or reboot instruction."
            .to_string()
    } else if lower.contains("lighting not supported on this system") {
        "No lighting backend is available on this machine.".to_string()
    } else if lower.contains("rgb colour requires asus aura support")
        || lower.contains("rgb color is not supported by the sysfs led backend")
    {
        "RGB colour requires ASUS Aura support. Current backend only supports keyboard brightness."
            .to_string()
    } else if lower.contains("rgb colour is not exposed")
        || lower.contains("rgb color is not exposed")
    {
        "asusd is available, but it does not expose a writable Aura RGB colour control.".to_string()
    } else if lower.contains("lighting mode")
        && lower.contains("not supported by the sysfs led backend")
    {
        "The current lighting backend supports only Off and Static.".to_string()
    } else if lower.contains("session dbus unavailable")
        || lower.contains("failed to connect to daemon proxy")
    {
        "rog-helperd is not reachable on the session bus.".to_string()
    } else {
        match ErrorCategory::classify_message(error) {
            ErrorCategory::PermissionDenied => {
                "This write was blocked by the active backend. Review Setup & Access to see whether administrator authorization or an external service is required."
                    .to_string()
            }
            ErrorCategory::ReadOnly => {
                "This control is read-only for the current backend or user.".to_string()
            }
            ErrorCategory::MissingDependency => {
                "A required service is missing or not running. Open Diagnostics for setup details."
                    .to_string()
            }
            ErrorCategory::Unsupported => {
                "This control is not supported by the active hardware backend.".to_string()
            }
            ErrorCategory::TransientFailure | ErrorCategory::Unavailable => {
                "The control is temporarily unavailable. Check the daemon and backend status, then retry."
                    .to_string()
            }
            ErrorCategory::InvalidInput | ErrorCategory::Unknown => error
                .split_once(": ")
                .map_or_else(|| error.to_string(), |(_, suffix)| suffix.to_string()),
        }
    }
}

fn cpu_has_access_issue(caps: &CpuCaps) -> bool {
    caps.control_access.iter().any(|control| {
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
}

fn cpu_banner_title(caps: &CpuCaps) -> String {
    if caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::AuthorizationRequired)
    {
        "Administrator access required for some CPU controls".to_string()
    } else if caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::AuthorizationDenied)
    {
        "Administrator authorization was denied".to_string()
    } else if caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::HelperMissing)
    {
        "ROG Helper privileged service is unavailable or not installed".to_string()
    } else if caps.control_access.iter().any(|control| {
        matches!(
            control.status,
            CpuAccessState::PermissionDenied | CpuAccessState::ReadOnly
        )
    }) {
        "CPU controls are visible, but writes are blocked".to_string()
    } else if caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::MissingBackend)
    {
        "Some CPU controls need backend support".to_string()
    } else if caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::TemporarilyUnavailable)
    {
        "Some CPU controls could not be confirmed right now".to_string()
    } else {
        "Some CPU controls are not supported here".to_string()
    }
}

fn cpu_access_report_text(caps: &CpuCaps) -> String {
    let mut out = String::new();
    out.push_str("CPU Write Access\n");
    out.push_str("----------------\n");
    if caps.control_access.is_empty() {
        out.push_str("No CPU write access data available.\n");
        return out;
    }

    for control in &caps.control_access {
        let supported = !matches!(
            control.status,
            CpuAccessState::Unknown | CpuAccessState::Unsupported | CpuAccessState::MissingBackend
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
        if control.paths.is_empty() {
            out.push_str("  (no paths detected)\n");
            continue;
        }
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
    out.push_str("  ls -l /sys/devices/system/cpu/cpufreq/policy*/energy_performance_preference\n");
    out.push_str("  ls -l /sys/devices/system/cpu/cpufreq/policy*/scaling_{min,max}_freq\n");
    out.push_str("  ls -l /sys/devices/system/cpu/intel_pstate/no_turbo\n");
    out.push_str("  ls -l /sys/devices/system/cpu/cpu*/online\n");
    out.push_str("  systemctl --user restart rog-helperd\n");
    out.push_str("  systemctl status rog-helper-privileged.service\n");
    out.push_str("\nDirect writes are preferred. Supported permission-blocked controls use the typed privileged helper only after Apply is selected.\n");

    out
}

fn cpu_diagnostics_text(caps: &CpuCaps, cpu: Option<&CpuTelemetry>) -> String {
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
    if !caps.sysfs_paths.is_empty() {
        out.push_str("sysfs_paths:\n");
        for path in &caps.sysfs_paths {
            out.push_str(&format!("  {path}\n"));
        }
    }
    out.push('\n');
    out.push_str(&cpu_access_report_text(caps));

    out.push_str("\nCurrent\n");
    out.push_str("-------\n");
    if let Some(cpu) = cpu {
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
            let thread_label = format_cpu_thread_position(core.thread_index, core.thread_count);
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
    } else {
        out.push_str("CPU telemetry unavailable.\n");
    }

    out
}

fn normalize_label(v: &str) -> String {
    v.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect()
}

fn is_placeholder_text(v: &str) -> bool {
    let trimmed = v.trim();
    trimmed.is_empty() || trimmed == "(n/a)"
}

fn profile_name_is(v: &str, expected: &str) -> bool {
    normalize_label(v) == normalize_label(expected)
}

fn tray_profile_index_from_text(v: &str) -> usize {
    let key = normalize_label(v);
    match key.as_str() {
        "silent" | "quiet" | "lowpower" => 0,
        "balanced" => 1,
        "turbo" | "performance" => 2,
        _ => 1,
    }
}

fn gpu_mode_index_in_supported(current: &str, supported: &[String]) -> Option<usize> {
    let current = normalize_label(current);
    supported.iter().position(|candidate| {
        let candidate = normalize_label(candidate);
        current == candidate
            || matches!(
                (current.as_str(), candidate.as_str()),
                ("dedicated", "asusmuxdgpu") | ("discrete", "asusmuxdgpu")
            )
    })
}

fn pref_value_row(group: &adw::PreferencesGroup, title: &str, monospace: bool) -> gtk::Label {
    let row = adw::ActionRow::builder().title(title).build();
    let value = gtk::Label::new(Some("(n/a)"));
    value.set_xalign(1.0);
    value.set_halign(gtk::Align::End);
    value.set_wrap(true);
    value.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    value.set_single_line_mode(false);
    value.set_ellipsize(gtk::pango::EllipsizeMode::None);
    value.set_justify(gtk::Justification::Right);
    value.set_width_chars(14);
    value.set_max_width_chars(48);
    value.set_size_request(150, -1);
    if monospace {
        value.add_css_class("monospace");
    }
    row.add_suffix(&value);
    row.set_activatable(false);
    group.add(&row);
    value
}

fn settings_switch_row(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    active: bool,
) -> gtk::Switch {
    let switch = gtk::Switch::new();
    switch.set_active(active);
    switch.set_valign(gtk::Align::Center);
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    row.add_suffix(&switch);
    row.set_activatable(false);
    group.add(&row);
    switch
}

fn setup_pref_row(group: &adw::PreferencesGroup, title: &str) -> (adw::ActionRow, gtk::Label) {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle("Checking readiness…")
        .build();
    let value = gtk::Label::new(Some("Checking"));
    value.add_css_class("setup-status-value");
    value.set_halign(gtk::Align::End);
    value.set_valign(gtk::Align::Center);
    row.add_suffix(&value);
    row.set_activatable(false);
    group.add(&row);
    (row, value)
}

fn setup_access_row(group: &adw::PreferencesGroup, title: &str) -> SetupAccessRow {
    let (row, value) = setup_pref_row(group, title);
    SetupAccessRow { row, value }
}

fn set_setup_access(row: &SetupAccessRow, state: AccessUiState, subtitle: &str) {
    set_setup_access_label(row, state, state.label(), subtitle);
}

fn set_setup_access_label(row: &SetupAccessRow, state: AccessUiState, label: &str, subtitle: &str) {
    row.value.set_text(label);
    set_setup_value_status(&row.value, state.css_class());
    row.row.set_subtitle(subtitle);
}

fn feature_access_ui_state(access: &FeatureAvailability) -> AccessUiState {
    match access.status {
        FeatureAccessState::Unknown => AccessUiState::Checking,
        FeatureAccessState::Available => AccessUiState::Available,
        FeatureAccessState::Unsupported => AccessUiState::UnsupportedHardware,
        FeatureAccessState::MissingBackend => AccessUiState::BackendMissing,
        FeatureAccessState::PermissionDenied => AccessUiState::ReadOnly,
        FeatureAccessState::TemporarilyUnavailable => AccessUiState::Unavailable,
    }
}

fn update_setup_feature_row(
    row: &adw::ActionRow,
    value: &gtk::Label,
    access: &FeatureAvailability,
) {
    let state = feature_access_ui_state(access);
    value.set_text(state.label());
    set_setup_value_status(value, state.css_class());
    row.set_subtitle(&access.reason);
}

fn helper_access_state(status: Option<&PrivilegedStatus>) -> AccessUiState {
    let Some(status) = status else {
        return AccessUiState::Checking;
    };
    if !status.system_bus_connected {
        AccessUiState::Unavailable
    } else if !status.privileged_helper_installed {
        AccessUiState::PrivilegedHelperMissing
    } else if !status.privileged_helper_reachable || !status.privileged_helper_compatible {
        AccessUiState::SetupRequired
    } else {
        AccessUiState::Available
    }
}

fn cpu_privileged_access_state(
    status: Option<&PrivilegedStatus>,
    cpu_caps: &CpuCaps,
) -> AccessUiState {
    let hardware_supported = cpu_caps.control_access.iter().any(|control| {
        !matches!(
            control.status,
            CpuAccessState::Unknown | CpuAccessState::Unsupported | CpuAccessState::MissingBackend
        )
    });
    if !hardware_supported {
        return AccessUiState::UnsupportedHardware;
    }
    if cpu_caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::AuthorizationDenied)
    {
        return AccessUiState::AuthorizationDenied;
    }
    if cpu_caps
        .control_access
        .iter()
        .any(|control| control.authorization == CpuAuthorization::Authorized)
    {
        return AccessUiState::Authorized;
    }
    if cpu_caps.control_access.iter().any(|control| {
        control.status == CpuAccessState::AuthorizationRequired
            || control.authorization == CpuAuthorization::Required
    }) {
        return AccessUiState::AvailableWithAdministrator;
    }
    if cpu_caps
        .control_access
        .iter()
        .any(|control| control.status == CpuAccessState::HelperMissing)
    {
        return AccessUiState::PrivilegedHelperMissing;
    }
    match status {
        Some(status)
            if status
                .privileged_categories_available
                .contains(&PrivilegedCategory::Cpu) =>
        {
            AccessUiState::Available
        }
        Some(_) => AccessUiState::PrivilegedHelperMissing,
        None => AccessUiState::Checking,
    }
}

fn fan_privileged_access_state(
    status: Option<&PrivilegedStatus>,
    fan_state: &FanState,
) -> AccessUiState {
    if fan_state.fans.is_empty() {
        return AccessUiState::UnsupportedHardware;
    }
    let safe_mapping = fan_state.fans.iter().any(|fan| {
        fan.pwm_endpoint_verified
            && (fan.fan_write_policy.abi_detected
                || fan.fan_write_policy.recovery_available
                || fan.controllable)
    });
    if !safe_mapping {
        return AccessUiState::UnsafeMapping;
    }
    if fan_state.fans.iter().any(|fan| {
        fan.fan_write_policy.abi_detected
            && matches!(
                fan.fan_write_policy.reason.as_str(),
                "no_exact_validation_record" | "record_not_approved"
            )
    }) {
        return AccessUiState::PhysicalValidationRequired;
    }
    if fan_state
        .fans
        .iter()
        .any(|fan| fan.authorization == "denied")
    {
        return AccessUiState::AuthorizationDenied;
    }
    if fan_state
        .fans
        .iter()
        .any(|fan| fan.authorization == "authorized")
    {
        return AccessUiState::Authorized;
    }
    if fan_state
        .fans
        .iter()
        .any(|fan| fan.access_state == "authorization_required")
    {
        return AccessUiState::AvailableWithAdministrator;
    }
    if fan_state.fans.iter().any(|fan| fan.direct_write) {
        return AccessUiState::NotRequired;
    }
    match status {
        Some(status)
            if status
                .privileged_categories_available
                .contains(&PrivilegedCategory::Fans) =>
        {
            AccessUiState::ReadOnly
        }
        Some(status)
            if !status.privileged_helper_installed || !status.privileged_helper_reachable =>
        {
            AccessUiState::PrivilegedHelperMissing
        }
        Some(status) if !status.privileged_helper_compatible => AccessUiState::SetupRequired,
        Some(_) => AccessUiState::BackendMissing,
        None => AccessUiState::Checking,
    }
}

fn lighting_privileged_access_state(
    status: Option<&PrivilegedStatus>,
    lighting: Option<&LightingInfo>,
    caps: &DeviceCaps,
) -> AccessUiState {
    if !caps.has_kbd_backlight && lighting.is_none() {
        return AccessUiState::UnsupportedHardware;
    }
    if let Some(lighting) = lighting {
        if lighting.direct_writable {
            return AccessUiState::NotRequired;
        }
        if lighting.authorization == "denied" {
            return AccessUiState::AuthorizationDenied;
        }
        if lighting.authorization == "authorized" {
            return AccessUiState::Authorized;
        }
        if lighting.privileged_writable && lighting.authorization_required {
            return AccessUiState::AvailableWithAdministrator;
        }
        if lighting.privileged_writable {
            return AccessUiState::Available;
        }
    }
    match status {
        Some(status)
            if status
                .privileged_categories_available
                .contains(&PrivilegedCategory::Lighting) =>
        {
            AccessUiState::ReadOnly
        }
        Some(_) => AccessUiState::PrivilegedHelperMissing,
        None => AccessUiState::Checking,
    }
}

fn update_administrator_access_rows(
    status: Option<&PrivilegedStatus>,
    cpu_caps: &CpuCaps,
    fan_state: &FanState,
    lighting: Option<&LightingInfo>,
    caps: &DeviceCaps,
    rows: &AdministratorAccessRows,
) {
    let helper_state = helper_access_state(status);
    let helper_label = match helper_state {
        AccessUiState::Available => "Installed",
        AccessUiState::PrivilegedHelperMissing => "Missing",
        _ => helper_state.label(),
    };
    let helper_detail = match status {
        Some(status) if status.privileged_helper_reachable && status.privileged_helper_compatible => {
            "The on-demand service is compatible. It is used only for validated per-operation fallbacks."
        }
        Some(status) if status.privileged_helper_installed => {
            "The service is installed but could not be reached or its API is incompatible."
        }
        Some(_) => {
            "Install the packaged rog-helper-privileged service to unlock supported permission-blocked controls."
        }
        None => "Refresh checks to inspect the optional privileged service.",
    };
    set_setup_access_label(&rows.helper, helper_state, helper_label, helper_detail);

    let system_bus_state = match status {
        Some(status) if status.system_bus_connected => AccessUiState::Available,
        Some(_) => AccessUiState::Unavailable,
        None => AccessUiState::Checking,
    };
    set_setup_access_label(
        &rows.system_bus,
        system_bus_state,
        if system_bus_state == AccessUiState::Available {
            "Connected"
        } else {
            system_bus_state.label()
        },
        "System services and the privileged helper communicate over the system bus.",
    );

    let polkit_state = match status {
        Some(status) if status.polkit_available => AccessUiState::Available,
        Some(_) => AccessUiState::Unavailable,
        None => AccessUiState::Checking,
    };
    set_setup_access(
        &rows.polkit,
        polkit_state,
        "PolicyKit authorizes the original DBus caller only when a privileged action is attempted.",
    );

    let cpu_state = cpu_privileged_access_state(status, cpu_caps);
    set_setup_access(
        &rows.cpu,
        cpu_state,
        match cpu_state {
            AccessUiState::AvailableWithAdministrator => {
                "Supported CPU controls stay enabled. Use Apply to authenticate for the selected change."
            }
            AccessUiState::Authorized => "A CPU control was authorized during this session.",
            AccessUiState::AuthorizationDenied => {
                "Administrator authorization was denied. Apply again to retry."
            }
            AccessUiState::PrivilegedHelperMissing => {
                "Supported CPU controls need rog-helper-privileged because direct sysfs writes are blocked."
            }
            AccessUiState::UnsupportedHardware => {
                "No supported CPU write endpoint was detected; CPU telemetry remains available."
            }
            _ => "Direct CPU writes remain preferred; the helper is only a permission fallback.",
        },
    );

    let fan_state_value = fan_privileged_access_state(status, fan_state);
    set_setup_access(
        &rows.fans,
        fan_state_value,
        match fan_state_value {
            AccessUiState::UnsafeMapping => {
                "Fan RPM telemetry is available, but no safe writable fan interface was confirmed."
            }
            AccessUiState::PhysicalValidationRequired => {
                "The ASUS curve ABI is readable. Custom Apply remains blocked until this exact model, BIOS, kernel, driver, and fan channel pass supervised physical validation."
            }
            AccessUiState::ReadOnly => {
                "A safe fan interface is detected, but it is not currently writable."
            }
            AccessUiState::AvailableWithAdministrator => {
                "Use a fan Apply action to authenticate; simply opening Cooling never prompts."
            }
            AccessUiState::PrivilegedHelperMissing => {
                "A verified fan interface needs rog-helper-privileged for writes."
            }
            AccessUiState::SetupRequired => {
                "The privileged helper is installed but its API is incompatible with this daemon."
            }
            AccessUiState::BackendMissing => {
                "The helper is available, but it does not advertise the fan-control category."
            }
            _ => "Only verified fan mappings can cross the privileged boundary.",
        },
    );

    let lighting_state = lighting_privileged_access_state(status, lighting, caps);
    set_setup_access(
        &rows.lighting,
        lighting_state,
        match lighting_state {
            AccessUiState::NotRequired => {
                "The verified asusd or directly writable LED backend handles lighting."
            }
            AccessUiState::AvailableWithAdministrator => {
                "Use Apply lighting to authenticate for the approved keyboard-brightness fallback."
            }
            AccessUiState::PrivilegedHelperMissing => {
                "Keyboard brightness is readable, but the optional lighting helper is unavailable."
            }
            AccessUiState::UnsupportedHardware => {
                "No supported keyboard-lighting interface was detected."
            }
            _ => "RGB and Aura modes never use a generic root hardware API.",
        },
    );

    let gpu_state = if caps.gpu_backend == "supergfxd" {
        AccessUiState::Available
    } else {
        AccessUiState::ExternalServiceRequired
    };
    set_setup_access_label(
        &rows.gpu,
        gpu_state,
        "Handled by supergfxd",
        if caps.gpu_backend == "supergfxd" {
            "supergfxd owns GPU mode validation, switching, authorization, and transition safety."
        } else {
            "supergfxd is required for GPU mode switching; root access to ROG Helper is not a substitute."
        },
    );

    let (battery_state, battery_label, battery_detail) = match caps.battery_limit_backend.as_str() {
        "asusd" => (
            AccessUiState::Available,
            "Handled by asusd",
            "asusd remains the preferred battery charge-limit backend and owns its service authorization.",
        ),
        "power_supply_sysfs" if caps.battery_limit_direct_write => (
            AccessUiState::NotRequired,
            "Direct kernel interface",
            "asusd does not expose this feature; the validated standard battery threshold is directly writable.",
        ),
        "power_supply_sysfs" if caps.battery_limit_privileged_write => (
            AccessUiState::AvailableWithAdministrator,
            "Administrator access required",
            "asusd does not expose this feature; Apply may use the validated standard battery-threshold fallback.",
        ),
        _ if caps.charge_limit_access.status == FeatureAccessState::MissingBackend => (
            AccessUiState::ExternalServiceRequired,
            "asusd required",
            "Install or start asusd when no safe standard kernel fallback is available.",
        ),
        _ => (
            AccessUiState::UnsupportedHardware,
            "Unsupported hardware",
            "No maintainable battery charge-limit backend was detected.",
        ),
    };
    set_setup_access_label(&rows.battery, battery_state, battery_label, battery_detail);
}

fn privilege_diagnostics_text(
    status: Option<&PrivilegedStatus>,
    cpu_caps: &CpuCaps,
    fan_state: &FanState,
    lighting: Option<&LightingInfo>,
    caps: &DeviceCaps,
) -> String {
    let mut lines = vec![
        "ROG Helper Privilege Diagnostics".to_string(),
        "================================".to_string(),
        String::new(),
    ];
    if let Some(status) = status {
        lines.extend([
            format!("system_bus_connected: {}", status.system_bus_connected),
            format!(
                "privileged_helper_installed: {}",
                status.privileged_helper_installed
            ),
            format!(
                "privileged_helper_reachable: {}",
                status.privileged_helper_reachable
            ),
            format!(
                "privileged_helper_compatible: {}",
                status.privileged_helper_compatible
            ),
            format!("polkit_available: {}", status.polkit_available),
            format!(
                "authorization_state: {}",
                status.authorization_state.as_str()
            ),
            format!(
                "categories: {}",
                status
                    .privileged_categories_available
                    .iter()
                    .map(|category| category.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ]);
    } else {
        lines.push("privileged_status: not received".to_string());
    }

    lines.push(String::new());
    lines.push("CPU controls:".to_string());
    if cpu_caps.control_access.is_empty() {
        lines.push("  no structured access rows".to_string());
    } else {
        for control in &cpu_caps.control_access {
            lines.push(format!(
                "  {}: status={}, direct={}, privileged={}, authorization={}",
                control.kind.as_str(),
                control.status.as_str(),
                control.direct_write,
                control.privileged_write,
                control.authorization.as_str()
            ));
        }
    }

    lines.push(String::new());
    lines.push("Fan controls:".to_string());
    if fan_state.fans.is_empty() {
        lines.push("  unsupported: no fan interface detected".to_string());
    } else {
        for fan in &fan_state.fans {
            lines.push(format!(
                "  {}: safe_mapping={}, direct={}, privileged={}, authorization={}, access={}",
                fan.id,
                fan.pwm_endpoint_verified,
                fan.direct_write,
                fan.privileged_write,
                fan.authorization,
                fan.access_state
            ));
        }
    }

    lines.push(String::new());
    lines.push("Lighting controls:".to_string());
    if let Some(lighting) = lighting {
        lines.push(format!(
            "  backend={}, direct={}, privileged={}, authorization={}, status={}",
            lighting.backend,
            lighting.direct_writable,
            lighting.privileged_writable,
            lighting.authorization,
            lighting.status
        ));
    } else {
        lines.push("  no lighting state received".to_string());
    }

    lines.push(String::new());
    lines.push(format!(
        "GPU mode: backend={}, access=external-service",
        caps.gpu_backend
    ));
    lines.push(format!(
        "Battery limit: backend={}, direct={}, privileged={}, authorization={}",
        caps.battery_limit_backend,
        caps.battery_limit_direct_write,
        caps.battery_limit_privileged_write,
        caps.battery_limit_authorization
    ));
    lines.push(String::new());
    lines.push(
        "Authorization is per operation. This report does not perform an authorization check."
            .to_string(),
    );
    lines.join("\n")
}

fn update_setup_dependency_row(
    status: &SetupStatus,
    kind: DependencyKind,
    row: &adw::ActionRow,
    value: &gtk::Label,
) {
    if let Some(dependency) = status.dependency(kind) {
        value.set_text(setup_dependency_label(kind, dependency.state));
        set_setup_value_status(
            value,
            match dependency.state {
                DependencyState::Connected | DependencyState::Ready => "status-ok",
                DependencyState::NotRelevant | DependencyState::Unknown => "status-info",
                DependencyState::NotAvailable | DependencyState::Inactive => "status-warning",
                DependencyState::Unreachable | DependencyState::Incompatible => "status-error",
            },
        );
        let required_for = if dependency.required_for.is_empty() {
            String::new()
        } else {
            format!(" Required for: {}.", dependency.required_for.join(", "))
        };
        row.set_subtitle(&format!("{}{required_for}", dependency.summary));
    } else {
        value.set_text("Checking");
        row.set_subtitle("No readiness result has been received yet.");
    }
}

fn setup_dependency_label(kind: DependencyKind, state: DependencyState) -> &'static str {
    if kind != DependencyKind::RogHelperd && state == DependencyState::NotAvailable {
        "Missing optional backend"
    } else {
        state.label()
    }
}

fn update_setup_permission_row(
    status: &SetupStatus,
    kind: PermissionKind,
    row: &adw::ActionRow,
    value: &gtk::Label,
) {
    if let Some(permission) = status.permission(kind) {
        value.set_text(setup_permission_label(kind, permission.state));
        set_setup_value_status(
            value,
            match permission.state {
                PermissionState::Writable => "status-ok",
                PermissionState::Unknown
                | PermissionState::Unsupported
                | PermissionState::ReadOnly
                    if kind == PermissionKind::FanControls =>
                {
                    "status-info"
                }
                PermissionState::Unknown | PermissionState::Unsupported => "status-info",
                PermissionState::AuthorizationRequired | PermissionState::ReadOnly => {
                    "status-warning"
                }
                PermissionState::AuthorizationDenied
                | PermissionState::HelperMissing
                | PermissionState::Unavailable => "status-error",
            },
        );
        row.set_subtitle(&permission.summary);
    } else {
        value.set_text("Checking");
        row.set_subtitle("No permission result has been received yet.");
    }
}

fn setup_permission_label(kind: PermissionKind, state: PermissionState) -> &'static str {
    match (kind, state) {
        (PermissionKind::FanControls, PermissionState::ReadOnly) => "Telemetry only",
        (PermissionKind::CpuPolicyWrites, PermissionState::AuthorizationRequired) => {
            "Authentication on Apply"
        }
        _ => state.label(),
    }
}

fn set_setup_value_status(value: &gtk::Label, class_name: &str) {
    for class in ["status-ok", "status-info", "status-warning", "status-error"] {
        value.remove_css_class(class);
    }
    value.add_css_class(class_name);
}

fn dashboard_nav_card(
    card: &MetricCard,
    stack: &adw::ViewStack,
    page_name: &'static str,
    accessible_label: &'static str,
) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("dashboard-card-button");
    button.set_hexpand(true);
    button.set_tooltip_text(Some(accessible_label));
    button.update_property(&[gtk::accessible::Property::Label(accessible_label)]);
    button.set_child(Some(card.widget()));
    let stack = stack.clone();
    button.connect_clicked(move |_| stack.set_visible_child_name(page_name));
    button
}

fn dashboard_panel(title: &str, icon_name: &str) -> (gtk::Box, gtk::Box) {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.add_css_class("surface-card");
    root.add_css_class("dashboard-panel");
    root.set_hexpand(true);
    root.set_vexpand(false);
    root.set_valign(gtk::Align::Start);

    let heading = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(17);
    icon.add_css_class("dashboard-panel-icon");
    icon.set_accessible_role(gtk::AccessibleRole::Img);
    let label = gtk::Label::new(Some(title));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.add_css_class("dashboard-panel-title");
    heading.append(&icon);
    heading.append(&label);

    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    root.append(&heading);
    root.append(&body);
    (root, body)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DashboardLayout {
    Narrow,
    Medium,
    Wide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FanLayout {
    Narrow,
    Medium,
    Wide,
}

fn update_fan_flow_layout(
    width: i32,
    page: &gtk::Box,
    status_pills: &gtk::FlowBox,
    gauges: &gtk::FlowBox,
    rotors: &gtk::FlowBox,
    fan_cards: &gtk::FlowBox,
    previous: &std::cell::Cell<Option<FanLayout>>,
) {
    if width <= 0 {
        return;
    }
    let layout = fan_layout(width);
    if previous.replace(Some(layout)) == Some(layout) {
        return;
    }
    let (status_columns, gauge_columns, rotor_columns, card_columns) = match layout {
        FanLayout::Narrow => (2, 1, 2, 1),
        FanLayout::Medium => (4, 2, 3, 1),
        FanLayout::Wide => (4, 2, 4, 2),
    };
    let horizontal_margin = match layout {
        FanLayout::Narrow => 16,
        FanLayout::Medium => 20,
        FanLayout::Wide => 24,
    };
    page.set_margin_start(horizontal_margin);
    page.set_margin_end(horizontal_margin);
    for (flow, columns) in [
        (status_pills, status_columns),
        (gauges, gauge_columns),
        (rotors, rotor_columns),
        (fan_cards, card_columns),
    ] {
        flow.set_max_children_per_line(columns);
    }
}

fn fan_layout(width: i32) -> FanLayout {
    match width {
        ..720 => FanLayout::Narrow,
        720..1120 => FanLayout::Medium,
        _ => FanLayout::Wide,
    }
}

fn dashboard_layout(width: i32) -> DashboardLayout {
    match width {
        ..640 => DashboardLayout::Narrow,
        640..1160 => DashboardLayout::Medium,
        _ => DashboardLayout::Wide,
    }
}

#[allow(clippy::too_many_arguments)]
fn update_dashboard_flow_layout(
    width: i32,
    primary_metrics: &gtk::FlowBox,
    secondary_metrics: &gtk::FlowBox,
    current_modes: &gtk::FlowBox,
    quick_performance: &gtk::FlowBox,
    cockpit_middle: &gtk::FlowBox,
    live_performance: &gtk::FlowBox,
    cockpit_lower: &gtk::FlowBox,
    previous: &std::cell::Cell<Option<DashboardLayout>>,
) {
    if width <= 0 {
        return;
    }

    let layout = dashboard_layout(width);
    if previous.replace(Some(layout)) == Some(layout) {
        return;
    }

    let secondary_columns = dashboard_secondary_columns(width);
    let mode_columns = dashboard_mode_columns(width);
    let columns = match layout {
        DashboardLayout::Narrow => [1, secondary_columns, mode_columns, 1, 1, 1, 1],
        DashboardLayout::Medium => [2, secondary_columns, mode_columns, 2, 1, 2, 1],
        DashboardLayout::Wide => [3, secondary_columns, mode_columns, 2, 2, 2, 2],
    };
    for (flow, max) in [
        (primary_metrics, columns[0]),
        (secondary_metrics, columns[1]),
        (current_modes, columns[2]),
        (quick_performance, columns[3]),
        (cockpit_middle, columns[4]),
        (live_performance, columns[5]),
        (cockpit_lower, columns[6]),
    ] {
        flow.set_max_children_per_line(max);
    }
}

fn dashboard_secondary_columns(width: i32) -> u32 {
    match dashboard_layout(width) {
        DashboardLayout::Narrow => 1,
        DashboardLayout::Medium => 3,
        DashboardLayout::Wide => 5,
    }
}

fn dashboard_mode_columns(width: i32) -> u32 {
    dashboard_secondary_columns(width)
}

fn dashboard_mode_item(title: &str) -> (gtk::Box, gtk::Label) {
    let item = gtk::Box::new(gtk::Orientation::Vertical, 2);
    item.add_css_class("dashboard-mode-item");
    item.set_hexpand(true);

    let title = gtk::Label::new(Some(title));
    title.set_xalign(0.0);
    title.add_css_class("dashboard-mode-title");
    let value = gtk::Label::new(Some("—"));
    value.set_xalign(0.0);
    value.set_ellipsize(gtk::pango::EllipsizeMode::End);
    value.add_css_class("dashboard-mode-value");
    item.append(&title);
    item.append(&value);
    (item, value)
}

fn dashboard_status_row(title: &str) -> (gtk::Box, gtk::Label, gtk::Label) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("dashboard-status-row");
    let indicator = gtk::Label::new(Some("●"));
    indicator.add_css_class("dashboard-status-indicator");
    let title = gtk::Label::new(Some(title));
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.add_css_class("dashboard-status-name");
    let value = gtk::Label::new(Some("—"));
    value.set_xalign(1.0);
    value.set_halign(gtk::Align::End);
    value.add_css_class("dashboard-status-value");
    row.append(&indicator);
    row.append(&title);
    row.append(&value);
    (row, indicator, value)
}

fn set_dashboard_status(indicator: &gtk::Label, label: &gtk::Label, text: &str, class: &str) {
    for old_class in ["status-ok", "status-info", "status-warning", "status-error"] {
        indicator.remove_css_class(old_class);
        label.remove_css_class(old_class);
    }
    label.set_text(text);
    indicator.add_css_class(class);
    label.add_css_class(class);
}

fn style_linked_toggle_row(row: &gtk::Box) {
    row.add_css_class("linked");
    row.set_spacing(0);
    row.set_halign(gtk::Align::End);
    row.set_valign(gtk::Align::Center);
}

fn style_dropdown_control(dropdown: &gtk::DropDown) {
    dropdown.set_halign(gtk::Align::End);
    dropdown.set_valign(gtk::Align::Center);
}

fn style_apply_button(button: &gtk::Button) {
    button.set_halign(gtk::Align::End);
    button.set_valign(gtk::Align::Center);
    button.set_size_request(96, -1);
}

fn style_inline_control_box(control_box: &gtk::Box) {
    control_box.set_spacing(10);
    control_box.set_halign(gtk::Align::End);
    control_box.set_valign(gtk::Align::Center);
}

fn style_spin_control(spin: &gtk::SpinButton, width_chars: i32) {
    spin.set_width_chars(width_chars);
    spin.set_alignment(1.0);
    spin.set_halign(gtk::Align::End);
    spin.set_valign(gtk::Align::Center);
}

fn style_scale_control(scale: &gtk::Scale) {
    scale.set_digits(0);
    scale.set_hexpand(true);
    scale.set_valign(gtk::Align::Center);
}

fn style_combo_control(combo: &gtk::ComboBoxText) {
    combo.set_halign(gtk::Align::End);
    combo.set_valign(gtk::Align::Center);
}

fn format_cpu_freq_value(mhz: Option<u32>) -> String {
    mhz.map(|value| format!("{value} MHz"))
        .unwrap_or_else(|| "unavailable".to_string())
}

fn battery_capacity_display(
    capacity: Option<BatteryCapacity>,
    daemon_connected: bool,
) -> Option<(String, String, &'static str)> {
    if !daemon_connected {
        return None;
    }
    let capacity = capacity?;
    let capacity = BatteryCapacity::new(capacity.design, capacity.full_charge, capacity.unit)?;
    Some((
        format!("{:.1}", capacity.design),
        format!("{:.1}", capacity.full_charge),
        capacity.unit.label(),
    ))
}

fn cpu_dashboard_summary(cpu: &CpuTelemetry) -> String {
    let mut parts = Vec::new();
    if let Some(usage) = cpu.usage_percent {
        parts.push(format!("{usage:.0}% utilisation"));
    }
    if let Some(clock) = cpu.avg_freq_mhz {
        parts.push(format!("{:.2} GHz", clock / 1000.0));
    }
    if parts.is_empty() {
        "Telemetry available".to_string()
    } else {
        parts.join(" · ")
    }
}

fn dashboard_fresh_sample(value: Option<f32>, daemon_connected: bool) -> Option<f32> {
    value.filter(|value| daemon_connected && value.is_finite())
}

fn cpu_package_power_w(cpu: &CpuTelemetry) -> Option<f32> {
    cpu.package_power_w
        .filter(|value| value.is_finite() && *value >= 0.0)
}

fn render_cpu_package_power_cards(
    cpu_page: &MetricCard,
    dashboard: &MetricCard,
    cpu: Option<&CpuTelemetry>,
    daemon_connected: bool,
    sample_now_ms: u64,
    supported: bool,
) {
    let watts = cpu
        .filter(|cpu| {
            cpu.timestamp_ms > 0
                && sample_now_ms.saturating_sub(cpu.timestamp_ms) <= FAN_SAMPLE_MAX_AGE_MS
        })
        .and_then(cpu_package_power_w)
        .filter(|_| daemon_connected);
    if let Some(watts) = watts {
        cpu_page.widget().set_visible(true);
        cpu_page.set_value(format!("{watts:.1}"));
        cpu_page.set_unit(Some("W"));
        cpu_page.set_status_chip(Some("Reporting"));
        dashboard.set_value(format!("{watts:.1}"));
        dashboard.set_unit(Some("W"));
        dashboard.set_status_chip(Some("Reporting"));
    } else {
        cpu_page.widget().set_visible(supported);
        cpu_page.set_value("--");
        cpu_page.set_unit(None);
        cpu_page.set_status_chip(Some("Unavailable"));
        dashboard.set_value("—");
        dashboard.set_unit(None);
        dashboard.set_status_chip(Some("Unavailable"));
    }
}

fn gpu_dashboard_summary(
    telemetry: &TelemetrySnapshot,
    mode: Option<&str>,
    daemon_connected: bool,
) -> String {
    if !daemon_connected {
        return "Daemon offline".to_string();
    }
    let mut parts = Vec::new();
    if let Some(usage) = dashboard_fresh_sample(telemetry.gpu_usage_percent, daemon_connected) {
        parts.push(format!("{usage:.0}% load"));
    }
    if let (Some(used), Some(total)) = (
        telemetry.gpu_vram_used_bytes,
        telemetry.gpu_vram_total_bytes,
    ) {
        parts.push(format!(
            "{:.1} / {:.1} GiB VRAM",
            used as f64 / 1024_f64.powi(3),
            total as f64 / 1024_f64.powi(3)
        ));
    }
    if let Some(mode) = mode {
        parts.push(format!("Mode {mode}"));
    }
    if parts.is_empty() {
        if telemetry.gpu_temp_c.is_some() {
            "Telemetry available".to_string()
        } else {
            "Telemetry unavailable".to_string()
        }
    } else {
        parts.join(" · ")
    }
}

fn cpu_power_preset_summary(cpu: &CpuTelemetry) -> String {
    let mut parts = Vec::new();
    if let Some(governor) = cpu.governor.as_deref() {
        parts.push(format!("governor {governor}"));
    }
    if let Some(epp) = cpu.epp.as_deref() {
        parts.push(format!("EPP {epp}"));
    }

    if parts.is_empty() {
        "Choose Quiet, Balanced, or Performance, then apply.".to_string()
    } else {
        format!(
            "Current hint: {}. Choose a preset, then apply.",
            parts.join(" / ")
        )
    }
}

fn cpu_power_preset_from_epp(epp: Option<&str>) -> String {
    let epp = epp.map(normalize_label).unwrap_or_default();
    if epp.contains("power") {
        "Quiet".to_string()
    } else if epp.contains("perform") {
        "Performance".to_string()
    } else {
        "Balanced".to_string()
    }
}

fn cpu_quick_apply_subtitle(caps: &CpuCaps) -> String {
    let writable_controls = [
        CpuControlKind::Boost,
        CpuControlKind::PowerMode,
        CpuControlKind::FreqLimits,
    ]
    .into_iter()
    .filter(|kind| caps.control_actionable(*kind))
    .count();

    match writable_controls {
        0 => "Quick controls stay visible for diagnostics, but no quick CPU writes are available right now.".to_string(),
        1 => "Apply the writable quick-control change from this section.".to_string(),
        _ => "Apply staged turbo, preset, and frequency changes together.".to_string(),
    }
}

fn cpu_controls_require_authorization(caps: &CpuCaps, kinds: &[CpuControlKind]) -> bool {
    caps.control_access.iter().any(|control| {
        kinds.contains(&control.kind)
            && (control.status == CpuAccessState::AuthorizationRequired
                || control.authorization == CpuAuthorization::Required)
    })
}

fn cpu_policy_apply_subtitle(caps: &CpuCaps) -> String {
    let governor_writable = caps.control_actionable(CpuControlKind::Governor);
    let epp_writable = caps.control_actionable(CpuControlKind::Epp);

    match (governor_writable, epp_writable) {
        (true, true) => "Apply governor and EPP together.".to_string(),
        (true, false) => "Apply the selected governor.".to_string(),
        (false, true) => "Apply the selected EPP.".to_string(),
        (false, false) => {
            "Policy controls stay visible for diagnostics, but writes are not available right now."
                .to_string()
        }
    }
}

fn cpu_control_subtitle(
    caps: &CpuCaps,
    kind: CpuControlKind,
    available_text: &str,
    unsupported_text: &str,
) -> String {
    let access_reason = caps
        .control_access(kind)
        .map(|entry| entry.reason.trim())
        .filter(|reason| !reason.is_empty());

    match caps.control_state(kind) {
        CpuAccessState::Available => available_text.to_string(),
        CpuAccessState::AuthorizationRequired => access_reason
            .unwrap_or("Administrator access required. Apply to authenticate.")
            .to_string(),
        CpuAccessState::AuthorizationDenied => access_reason
            .unwrap_or("Administrator authorization was denied. Apply to retry.")
            .to_string(),
        CpuAccessState::HelperMissing => access_reason
            .unwrap_or("The privileged CPU helper is unavailable.")
            .to_string(),
        CpuAccessState::ReadOnly => access_reason
            .unwrap_or("This supported CPU control is read-only.")
            .to_string(),
        CpuAccessState::PermissionDenied => access_reason
            .unwrap_or("Readable, but not writable by the current user.")
            .to_string(),
        CpuAccessState::MissingBackend => access_reason
            .unwrap_or("Required CPU policy backend is not available.")
            .to_string(),
        CpuAccessState::TemporarilyUnavailable => access_reason
            .unwrap_or("Temporarily unavailable; inspect diagnostics.")
            .to_string(),
        CpuAccessState::Unsupported | CpuAccessState::Unknown => unsupported_text.to_string(),
    }
}

fn cpu_toggle_row_subtitle(
    core: &CpuCoreTelemetry,
    caps: &CpuCaps,
    core_online_writable: bool,
) -> String {
    let mut parts = vec![
        format_cpu_toggle_summary(
            core.physical_core_index,
            core.thread_index,
            core.thread_count,
        ),
        if core.online {
            "currently online".to_string()
        } else {
            "currently offline".to_string()
        },
    ];

    if core.logical_cpu_id == 0 {
        parts.push("CPU 0 stays online".to_string());
    } else if !caps.has_core_online {
        parts.push("Online/offline control is not supported".to_string());
    } else if !core_online_writable {
        parts.push("Read-only for the current user".to_string());
    } else {
        parts.push("Use the switch to stage a change".to_string());
    }

    parts.join("  |  ")
}

fn cpu_toggle_dialog_title(desired_online: bool) -> &'static str {
    if desired_online {
        "Bring Logical CPU Online?"
    } else {
        "Take Logical CPU Offline?"
    }
}

fn cpu_toggle_dialog_body(core: &CpuCoreTelemetry, desired_online: bool) -> String {
    let action = if desired_online {
        "bring it back online"
    } else {
        "take it offline"
    };
    format!(
        "Logical CPU {} maps to {}. Changing its online state can affect responsiveness, thermals, and scheduler behavior. Continue and {action}?",
        core.logical_cpu_id,
        format_cpu_toggle_summary(
            core.physical_core_index,
            core.thread_index,
            core.thread_count,
        ),
    )
}

fn build_detail_rows(group: &adw::PreferencesGroup, count: usize) -> Vec<DetailRow> {
    let mut rows = Vec::with_capacity(count);
    for _ in 0..count {
        rows.push(append_detail_row(group));
    }
    rows
}

fn update_detail_rows(rows: &[DetailRow], entries: &[(String, String)]) {
    for (idx, detail_row) in rows.iter().enumerate() {
        if let Some((title, value)) = entries.get(idx) {
            detail_row.row.set_title(title);
            detail_row.value_label.set_text(value);
            detail_row.row.set_visible(true);
        } else {
            detail_row.row.set_title("");
            detail_row.value_label.set_text("");
            detail_row.row.set_visible(false);
        }
    }
}

fn append_detail_row(group: &adw::PreferencesGroup) -> DetailRow {
    let row = adw::ActionRow::builder().title("").build();
    let value = gtk::Label::new(Some(""));
    value.set_xalign(1.0);
    value.set_halign(gtk::Align::End);
    value.add_css_class("monospace");
    row.add_suffix(&value);
    row.set_activatable(false);
    row.set_visible(false);
    group.add(&row);
    DetailRow {
        row,
        value_label: value,
    }
}

fn update_detail_rows_dynamic(
    group: &adw::PreferencesGroup,
    rows: &mut Vec<DetailRow>,
    entries: &[(String, String)],
) {
    while rows.len() < entries.len() {
        rows.push(append_detail_row(group));
    }
    update_detail_rows(rows, entries);
}

fn lighting_from_dbus(map: HashMap<String, OwnedValue>) -> Option<LightingInfo> {
    let supported_modes =
        dbus_decode::strings(&map, dbus_keys::lighting::SUPPORTED_MODES).unwrap_or_default();
    let supported_zones =
        dbus_decode::strings(&map, dbus_keys::lighting::SUPPORTED_ZONES).unwrap_or_default();
    let max_brightness =
        dbus_decode::unsigned(&map, dbus_keys::lighting::MAX_BRIGHTNESS).unwrap_or(0);
    let supports_brightness = dbus_decode::boolean(&map, dbus_keys::lighting::SUPPORTS_BRIGHTNESS)
        .unwrap_or(max_brightness > 0);
    let supports_modes = dbus_decode::boolean(&map, dbus_keys::lighting::SUPPORTS_MODES)
        .unwrap_or(!supported_modes.is_empty());

    Some(LightingInfo {
        backend: dbus_decode::string(&map, dbus_keys::lighting::BACKEND)
            .unwrap_or_else(|| "Unknown backend".to_string()),
        backend_kind: dbus_decode::string(&map, dbus_keys::lighting::BACKEND_KIND)
            .or_else(|| dbus_decode::string(&map, dbus_keys::lighting::BACKEND))
            .unwrap_or_else(|| "none".to_string()),
        device: dbus_decode::string(&map, dbus_keys::lighting::DEVICE)
            .unwrap_or_else(|| "Unknown device".to_string()),
        brightness: dbus_decode::unsigned(&map, dbus_keys::lighting::BRIGHTNESS).unwrap_or(0),
        max_brightness,
        can_set: dbus_decode::boolean(&map, dbus_keys::lighting::CAN_SET).unwrap_or(false),
        direct_writable: dbus_decode::boolean(&map, dbus_keys::lighting::DIRECT_WRITABLE)
            .unwrap_or(false),
        privileged_writable: dbus_decode::boolean(&map, dbus_keys::lighting::PRIVILEGED_WRITABLE)
            .unwrap_or(false),
        authorization_required: dbus_decode::boolean(
            &map,
            dbus_keys::lighting::AUTHORIZATION_REQUIRED,
        )
        .unwrap_or(false),
        authorization: dbus_decode::string(&map, dbus_keys::lighting::AUTHORIZATION)
            .unwrap_or_else(|| "not_applicable".to_string()),
        privileged_helper_installed: dbus_decode::boolean(
            &map,
            dbus_keys::lighting::PRIVILEGED_HELPER_INSTALLED,
        )
        .unwrap_or(false),
        privileged_helper_reachable: dbus_decode::boolean(
            &map,
            dbus_keys::lighting::PRIVILEGED_HELPER_REACHABLE,
        )
        .unwrap_or(false),
        privileged_helper_compatible: dbus_decode::boolean(
            &map,
            dbus_keys::lighting::PRIVILEGED_HELPER_COMPATIBLE,
        )
        .unwrap_or(false),
        polkit_available: dbus_decode::boolean(&map, dbus_keys::lighting::POLKIT_AVAILABLE)
            .unwrap_or(false),
        privileged_lighting_category_available: dbus_decode::boolean(
            &map,
            dbus_keys::lighting::PRIVILEGED_LIGHTING_CATEGORY_AVAILABLE,
        )
        .unwrap_or(false),
        write_path_ready: dbus_decode::boolean(&map, dbus_keys::lighting::WRITE_PATH_READY)
            .unwrap_or(false),
        mode: dbus_decode::string(&map, dbus_keys::lighting::MODE)
            .unwrap_or_else(|| "Current mode not reported".to_string()),
        supports_brightness,
        supports_modes,
        supports_rgb: dbus_decode::boolean(&map, dbus_keys::lighting::SUPPORTS_RGB)
            .unwrap_or(false),
        supports_argb: dbus_decode::boolean(&map, dbus_keys::lighting::SUPPORTS_ARGB)
            .unwrap_or(false),
        supports_zones: dbus_decode::boolean(&map, dbus_keys::lighting::SUPPORTS_ZONES)
            .unwrap_or(!supported_zones.is_empty()),
        supports_per_key: dbus_decode::boolean(&map, dbus_keys::lighting::SUPPORTS_PER_KEY)
            .unwrap_or(false),
        rgb_hex: dbus_decode::string(&map, dbus_keys::lighting::RGB_HEX),
        secondary_rgb_hex: dbus_decode::string(&map, dbus_keys::lighting::SECONDARY_RGB_HEX),
        supported_modes,
        supports_speed: dbus_decode::boolean(&map, dbus_keys::lighting::SUPPORTS_SPEED)
            .unwrap_or(false),
        supported_speeds: dbus_decode::strings(&map, dbus_keys::lighting::SUPPORTED_SPEEDS)
            .unwrap_or_default(),
        speed: dbus_decode::string(&map, dbus_keys::lighting::SPEED),
        supported_directions: dbus_decode::strings(&map, dbus_keys::lighting::SUPPORTED_DIRECTIONS)
            .unwrap_or_default(),
        direction: dbus_decode::string(&map, dbus_keys::lighting::DIRECTION),
        supported_zones,
        active_zone: dbus_decode::string(&map, dbus_keys::lighting::ACTIVE_ZONE),
        apply_outcome: dbus_decode::string(&map, dbus_keys::lighting::APPLY_OUTCOME),
        status: dbus_decode::string(&map, dbus_keys::lighting::STATUS)
            .unwrap_or_else(|| "unknown".to_string()),
        last_error: dbus_decode::string(&map, dbus_keys::lighting::LAST_ERROR),
        diagnostics_summary: dbus_decode::string(&map, dbus_keys::lighting::DIAGNOSTICS_SUMMARY),
        diagnostics_details: dbus_decode::string(&map, dbus_keys::lighting::DIAGNOSTICS_DETAILS),
        fallback_reason: dbus_decode::string(&map, dbus_keys::lighting::FALLBACK_REASON),
        unavailable_reason: dbus_decode::string(&map, dbus_keys::lighting::UNAVAILABLE_REASON),
        permission_warning: dbus_decode::string(&map, dbus_keys::lighting::PERMISSION_WARNING),
    })
}

fn fan_state_from_dbus(map: HashMap<String, OwnedValue>) -> FanState {
    let caps = map
        .get(dbus_keys::FAN_CAPS_KEY)
        .cloned()
        .and_then(|value| HashMap::<String, OwnedValue>::try_from(value).ok())
        .map(fan_caps_from_dbus)
        .unwrap_or_else(|| FanCaps::from_fans(&[]));
    let fans = map
        .get(dbus_keys::FAN_INFOS_KEY)
        .cloned()
        .and_then(|value| Vec::<HashMap<String, OwnedValue>>::try_from(value).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(fan_info_from_dbus)
        .collect::<Vec<_>>();
    let mode = map
        .get("mode")
        .and_then(|value| <&str>::try_from(value).ok())
        .map(FanControlMode::parse)
        .unwrap_or(FanControlMode::ReadOnly);
    let sync_enabled = map
        .get("sync_enabled")
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false);
    let last_action = map
        .get("last_action")
        .and_then(|value| <&str>::try_from(value).ok())
        .map(|value| value.to_string());
    let active_boost_fan_id = map
        .get("active_boost_fan_id")
        .and_then(|value| <&str>::try_from(value).ok())
        .map(|value| value.to_string());
    let active_boost_until_ms = map.get("active_boost_until_ms").and_then(u64_from_value);
    let active_curve_summary = map
        .get("active_curve_summary")
        .and_then(|value| <&str>::try_from(value).ok())
        .map(|value| value.to_string());
    let guardian_status = map
        .get(dbus_keys::fan_guardian::STATE)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(|state| rog_core::FanGuardianStatus {
            available: dbus_decode::boolean(&map, dbus_keys::fan_guardian::AVAILABLE)
                .unwrap_or(false),
            state: state.to_string(),
            recovery_armed: dbus_decode::boolean(&map, dbus_keys::fan_guardian::RECOVERY_ARMED)
                .unwrap_or(false),
            recovery_attempts: map
                .get(dbus_keys::fan_guardian::RECOVERY_ATTEMPTS)
                .and_then(u64_from_value)
                .and_then(|value| u8::try_from(value).ok())
                .unwrap_or(0),
            last_recovery_result: map
                .get(dbus_keys::fan_guardian::LAST_RECOVERY_RESULT)
                .and_then(|value| <&str>::try_from(value).ok())
                .unwrap_or("unknown")
                .to_string(),
        });
    let warnings = map
        .get("warnings")
        .cloned()
        .and_then(|value| Vec::<String>::try_from(value).ok())
        .unwrap_or_default();

    FanState {
        fans,
        caps,
        mode,
        sync_enabled,
        last_action,
        active_boost_fan_id,
        active_boost_until_ms,
        active_curve_summary,
        guardian_status,
        warnings,
    }
}

fn fan_caps_from_dbus(map: HashMap<String, OwnedValue>) -> FanCaps {
    FanCaps {
        has_fan_reading: dbus_decode::boolean(&map, dbus_keys::caps::HAS_FAN_READING)
            .unwrap_or(false),
        has_fan_curves: dbus_decode::boolean(&map, dbus_keys::caps::HAS_FAN_CURVES)
            .unwrap_or(false),
        fan_curve_readable: dbus_decode::boolean(&map, dbus_keys::fan_caps::FAN_CURVE_READABLE)
            .unwrap_or(false),
        fan_curve_writable: dbus_decode::boolean(&map, dbus_keys::fan_caps::FAN_CURVE_WRITABLE)
            .unwrap_or(false),
        fan_write_policy: fan_write_policy_from_dbus(&map),
        has_fan_manual_percent: dbus_decode::boolean(&map, dbus_keys::caps::HAS_FAN_MANUAL_PERCENT)
            .unwrap_or(false),
        has_fan_manual_rpm_target: dbus_decode::boolean(
            &map,
            dbus_keys::caps::HAS_FAN_MANUAL_RPM_TARGET,
        )
        .unwrap_or(false),
        has_individual_fan_control: dbus_decode::boolean(
            &map,
            dbus_keys::caps::HAS_INDIVIDUAL_FAN_CONTROL,
        )
        .unwrap_or(false),
        has_fan_sync_control: dbus_decode::boolean(&map, dbus_keys::caps::HAS_FAN_SYNC_CONTROL)
            .unwrap_or(false),
        has_fan_boost: dbus_decode::boolean(&map, dbus_keys::caps::HAS_FAN_BOOST).unwrap_or(false),
        fan_count: dbus_decode::unsigned_u32(&map, dbus_keys::caps::FAN_COUNT).unwrap_or(0),
        fan_mapping_confidence: dbus_decode::string(
            &map,
            dbus_keys::fan_caps::FAN_MAPPING_CONFIDENCE,
        )
        .as_deref()
        .map(FanMappingConfidence::parse)
        .unwrap_or(FanMappingConfidence::Unknown),
        fan_backend: dbus_decode::string(&map, dbus_keys::caps::FAN_BACKEND).unwrap_or_default(),
        endpoints: dbus_decode::strings(&map, dbus_keys::caps::ENDPOINTS).unwrap_or_default(),
        notes: dbus_decode::strings(&map, dbus_keys::caps::NOTES).unwrap_or_default(),
        warnings: dbus_decode::strings(&map, dbus_keys::fan_state::WARNINGS).unwrap_or_default(),
    }
}

fn fan_info_from_dbus(map: HashMap<String, OwnedValue>) -> Option<FanInfo> {
    fn s(map: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
        map.get(key)
            .and_then(|value| <&str>::try_from(value).ok())
            .map(|value| value.to_string())
    }
    fn b(map: &HashMap<String, OwnedValue>, key: &str) -> bool {
        map.get(key)
            .and_then(|value| bool::try_from(value).ok())
            .unwrap_or(false)
    }
    fn u32v(map: &HashMap<String, OwnedValue>, key: &str) -> Option<u32> {
        map.get(key)
            .and_then(u64_from_value)
            .and_then(|value| u32::try_from(value).ok())
    }
    fn u8v(map: &HashMap<String, OwnedValue>, key: &str) -> Option<u8> {
        map.get(key)
            .and_then(u64_from_value)
            .and_then(|value| u8::try_from(value).ok())
    }
    fn vec_string(map: &HashMap<String, OwnedValue>, key: &str) -> Vec<String> {
        map.get(key)
            .cloned()
            .and_then(|value| Vec::<String>::try_from(value).ok())
            .unwrap_or_default()
    }

    let id = s(&map, dbus_keys::FAN_INFO_ID_KEY)?;
    let curve_readback = map
        .get(dbus_keys::FAN_INFO_CURVE_READBACK_KEY)
        .cloned()
        .and_then(|value| HashMap::<String, OwnedValue>::try_from(value).ok())
        .and_then(|curve| fan_curve_readback_from_dbus(&id, curve));
    let current_rpm = u32v(&map, dbus_keys::FAN_INFO_CURRENT_RPM_KEY);
    let sampled_at_ms = map
        .get(dbus_keys::FAN_INFO_SAMPLED_AT_MS_KEY)
        .and_then(u64_from_value)
        .unwrap_or_else(|| current_rpm.map(|_| now_ms()).unwrap_or(0));
    Some(FanInfo {
        id,
        index: u32v(&map, dbus_keys::FAN_INFO_INDEX_KEY).unwrap_or(0),
        label: s(&map, dbus_keys::FAN_INFO_LABEL_KEY)?,
        mapping_confidence: s(&map, dbus_keys::FAN_INFO_MAPPING_CONFIDENCE_KEY)
            .map(|value| FanMappingConfidence::parse(&value))
            .unwrap_or(FanMappingConfidence::Unknown),
        current_rpm,
        telemetry_source: s(&map, dbus_keys::FAN_INFO_TELEMETRY_SOURCE_KEY)
            .unwrap_or_else(|| "unknown".to_string()),
        sampled_at_ms,
        freshness: s(&map, dbus_keys::FAN_INFO_FRESHNESS_KEY).unwrap_or_else(|| {
            if current_rpm.is_some() {
                "fresh"
            } else {
                "unknown"
            }
            .to_string()
        }),
        telemetry_reason: s(&map, dbus_keys::FAN_INFO_TELEMETRY_REASON_KEY)
            .unwrap_or_else(|| "legacy_contract".to_string()),
        min_rpm: u32v(&map, dbus_keys::FAN_INFO_MIN_RPM_KEY),
        max_rpm: u32v(&map, dbus_keys::FAN_INFO_MAX_RPM_KEY),
        current_percent: u8v(&map, dbus_keys::FAN_INFO_CURRENT_PERCENT_KEY),
        rpm_readable: b(&map, dbus_keys::FAN_INFO_RPM_READABLE_KEY),
        pwm_endpoint_verified: b(&map, dbus_keys::FAN_INFO_PWM_ENDPOINT_VERIFIED_KEY),
        direct_write: b(&map, dbus_keys::FAN_INFO_DIRECT_WRITE_KEY),
        privileged_write: b(&map, dbus_keys::FAN_INFO_PRIVILEGED_WRITE_KEY),
        authorization: s(&map, dbus_keys::FAN_INFO_AUTHORIZATION_KEY)
            .unwrap_or_else(|| "not_checked".to_string()),
        access_state: s(&map, dbus_keys::FAN_INFO_ACCESS_STATE_KEY)
            .unwrap_or_else(|| "telemetry_only".to_string()),
        controllable: b(&map, dbus_keys::FAN_INFO_CONTROLLABLE_KEY),
        supports_manual_percent: b(&map, dbus_keys::FAN_INFO_SUPPORTS_MANUAL_PERCENT_KEY),
        supports_manual_rpm_target: b(&map, dbus_keys::FAN_INFO_SUPPORTS_MANUAL_RPM_TARGET_KEY),
        supports_curve: b(&map, dbus_keys::FAN_INFO_SUPPORTS_CURVE_KEY),
        supports_auto: b(&map, dbus_keys::FAN_INFO_SUPPORTS_AUTO_KEY),
        fan_write_policy: fan_write_policy_from_dbus(&map),
        curve_readback,
        rollback_available: b(&map, dbus_keys::FAN_INFO_ROLLBACK_AVAILABLE_KEY),
        backend: s(&map, dbus_keys::FAN_INFO_BACKEND_KEY).unwrap_or_else(|| "unknown".to_string()),
        endpoints: vec_string(&map, dbus_keys::FAN_INFO_ENDPOINTS_KEY),
        notes: vec_string(&map, dbus_keys::FAN_INFO_NOTES_KEY),
        warnings: vec_string(&map, dbus_keys::FAN_INFO_WARNINGS_KEY),
    })
}

fn fan_write_policy_from_dbus(map: &HashMap<String, OwnedValue>) -> FanWritePolicyDecision {
    use dbus_keys::fan_caps as keys;
    let boolean = |key| {
        map.get(key)
            .and_then(|value| bool::try_from(value).ok())
            .unwrap_or(false)
    };
    let string = |key| {
        map.get(key)
            .and_then(|value| <&str>::try_from(value).ok())
            .unwrap_or_default()
            .to_string()
    };
    let u8_value = |key| {
        map.get(key)
            .and_then(u64_from_value)
            .and_then(|value| u8::try_from(value).ok())
    };
    let u32_value = |key| {
        map.get(key)
            .and_then(u64_from_value)
            .and_then(|value| u32::try_from(value).ok())
    };
    let state = match string(keys::WRITE_SUPPORT_STATE).as_str() {
        "unverified" => FanWriteSupportState::Unverified,
        "unsupported" => FanWriteSupportState::Unsupported,
        "verified_write" => FanWriteSupportState::VerifiedWrite,
        _ => FanWriteSupportState::ReadOnly,
    };
    FanWritePolicyDecision {
        state,
        reason: string(keys::WRITE_SUPPORT_REASON),
        explanation: string(keys::WRITE_SUPPORT_EXPLANATION),
        abi_detected: boolean(keys::CURVE_ABI_DETECTED),
        curve_readable: dbus_decode::boolean(map, keys::FAN_CURVE_READABLE).unwrap_or(false),
        backend_writable: boolean(keys::BACKEND_WRITABLE),
        helper_ready: boolean(keys::HELPER_READY),
        physical_validation_recorded: boolean(keys::PHYSICAL_VALIDATION_RECORDED),
        custom_curve_authorized: boolean(keys::CUSTOM_CURVE_AUTHORIZED),
        recovery_available: boolean(keys::RECOVERY_AVAILABLE),
        minimum_duty_percent: u8_value(keys::MINIMUM_DUTY_PERCENT),
        minimum_temperature_c: u8_value(keys::MINIMUM_TEMPERATURE_C),
        maximum_temperature_c: u8_value(keys::MAXIMUM_TEMPERATURE_C),
        high_temperature_c: u8_value(keys::HIGH_TEMPERATURE_C),
        high_temperature_minimum_duty_percent: u8_value(
            keys::HIGH_TEMPERATURE_MINIMUM_DUTY_PERCENT,
        ),
        terminal_temperature_c: u8_value(keys::TERMINAL_TEMPERATURE_C),
        terminal_duty_percent: u8_value(keys::TERMINAL_DUTY_PERCENT),
        minimum_active_rpm: u32_value(keys::MINIMUM_ACTIVE_RPM),
        sensor_minimum_temperature_c: u8_value(keys::SENSOR_MINIMUM_TEMPERATURE_C),
        temperature_sensor_id: map
            .get(keys::TEMPERATURE_SENSOR_ID)
            .and_then(|value| <&str>::try_from(value).ok())
            .map(str::to_string),
    }
}

fn fan_curve_readback_from_dbus(
    fan_id: &str,
    map: HashMap<String, OwnedValue>,
) -> Option<FanCurveReadback> {
    let enable_mode = map
        .get(dbus_keys::fan_curves::ENABLE_MODE)
        .and_then(u64_from_value)
        .and_then(|value| u8::try_from(value).ok())?;
    let raw_pwm = map
        .get(dbus_keys::fan_curves::RAW_PWM)
        .cloned()
        .and_then(|value| Vec::<u8>::try_from(value).ok())?;
    let rows = map
        .get(dbus_keys::fan_curves::POINTS)
        .cloned()
        .and_then(|value| Vec::<HashMap<String, OwnedValue>>::try_from(value).ok())?;
    let points = rows
        .into_iter()
        .map(|row| {
            Some(FanPoint {
                temp_c: row
                    .get(dbus_keys::fan_curves::TEMP_C)
                    .and_then(u64_from_value)
                    .and_then(|value| u8::try_from(value).ok())?,
                duty_percent: row
                    .get(dbus_keys::fan_curves::SPEED_PERCENT)
                    .and_then(u64_from_value)
                    .and_then(|value| u8::try_from(value).ok())?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    if points.len() != 8 || raw_pwm.len() != 8 {
        return None;
    }
    Some(FanCurveReadback {
        curve: FanCurve {
            domain: FanDomain::Other(fan_id.to_string()),
            points,
        },
        raw_pwm,
        enable_mode,
    })
}

fn fan_row_from_dbus(
    map: &HashMap<String, OwnedValue>,
    snapshot_timestamp_ms: u64,
) -> Option<FanTelemetry> {
    let hwmon_device = map
        .get(dbus_keys::FAN_ROW_HWMON_DEVICE_KEY)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(|value| value.to_string())?;
    let hwmon_path = map
        .get(dbus_keys::FAN_ROW_HWMON_PATH_KEY)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(|value| value.to_string())?;
    let input_path = map
        .get(dbus_keys::FAN_ROW_INPUT_PATH_KEY)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(|value| value.to_string())?;
    let display_label = map
        .get(dbus_keys::FAN_ROW_DISPLAY_LABEL_KEY)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(|value| value.to_string())?;

    let rpm = map
        .get(dbus_keys::FAN_ROW_RPM_KEY)
        .and_then(u64_from_value)
        .and_then(|value| u32::try_from(value).ok());
    Some(FanTelemetry {
        stable_id: map
            .get(dbus_keys::FAN_ROW_STABLE_ID_KEY)
            .and_then(|value| <&str>::try_from(value).ok())
            .unwrap_or("unknown")
            .to_string(),
        hwmon_device,
        hwmon_path,
        input_path,
        raw_label: map
            .get(dbus_keys::FAN_ROW_RAW_LABEL_KEY)
            .and_then(|value| <&str>::try_from(value).ok())
            .map(|value| value.to_string()),
        display_label,
        rpm,
        source: map
            .get(dbus_keys::FAN_ROW_SOURCE_KEY)
            .and_then(|value| <&str>::try_from(value).ok())
            .unwrap_or("unknown")
            .to_string(),
        sampled_at_ms: map
            .get(dbus_keys::FAN_ROW_SAMPLED_AT_MS_KEY)
            .and_then(u64_from_value)
            .unwrap_or(snapshot_timestamp_ms),
        freshness: map
            .get(dbus_keys::FAN_ROW_FRESHNESS_KEY)
            .and_then(|value| <&str>::try_from(value).ok())
            .unwrap_or(if rpm.is_some() { "fresh" } else { "unknown" })
            .to_string(),
        telemetry_available: map
            .get(dbus_keys::FAN_ROW_TELEMETRY_AVAILABLE_KEY)
            .and_then(|value| bool::try_from(value).ok())
            .unwrap_or(rpm.is_some()),
        telemetry_reason: map
            .get(dbus_keys::FAN_ROW_TELEMETRY_REASON_KEY)
            .and_then(|value| <&str>::try_from(value).ok())
            .unwrap_or(if rpm.is_some() {
                "legacy_numeric"
            } else {
                "legacy_contract"
            })
            .to_string(),
    })
}

fn clamped_scroller(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::new();
    clamp.set_maximum_size(1260);
    clamp.set_tightening_threshold(900);
    clamp.set_child(Some(child));

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&clamp));
    scroller
}

fn update_diagnostics_buffer(
    buffer: &gtk::TextBuffer,
    scroller: &gtk::ScrolledWindow,
    next_text: &str,
) {
    let current_text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true);
    if current_text.as_str() == next_text {
        return;
    }

    let adjustment = scroller.vadjustment();
    let scroll_value = adjustment.value();
    let selection = buffer
        .selection_bounds()
        .map(|(start, end)| (start.offset(), end.offset()));
    let cursor_offset = buffer.iter_at_mark(&buffer.get_insert()).offset();
    let max_offset = next_text.chars().count().min(i32::MAX as usize) as i32;

    buffer.set_text(next_text);

    if let Some((start_offset, end_offset)) = selection {
        let start_iter = buffer.iter_at_offset(start_offset.clamp(0, max_offset));
        let end_iter = buffer.iter_at_offset(end_offset.clamp(0, max_offset));
        buffer.select_range(&start_iter, &end_iter);
    } else {
        let cursor_iter = buffer.iter_at_offset(cursor_offset.clamp(0, max_offset));
        buffer.place_cursor(&cursor_iter);
    }

    restore_adjustment_value(&adjustment, scroll_value);
    glib::idle_add_local_once(move || {
        restore_adjustment_value(&adjustment, scroll_value);
    });
}

fn restore_adjustment_value(adjustment: &gtk::Adjustment, value: f64) {
    let lower = adjustment.lower();
    let upper = (adjustment.upper() - adjustment.page_size()).max(lower);
    adjustment.set_value(value.clamp(lower, upper));
}

fn rgba_to_hex(rgba: &gtk::gdk::RGBA) -> String {
    fn to_u8(v: f32) -> u8 {
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    }
    let r = to_u8(rgba.red());
    let g = to_u8(rgba.green());
    let b = to_u8(rgba.blue());
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn rgb_hex_to_rgba(value: &str) -> Option<gtk::gdk::RGBA> {
    if value.len() != 7 || !value.starts_with('#') {
        return None;
    }
    let rgb = RgbColor::parse_hex(value).ok()?;
    Some(gtk::gdk::RGBA::new(
        rgb.r as f32 / 255.0,
        rgb.g as f32 / 255.0,
        rgb.b as f32 / 255.0,
        1.0,
    ))
}

fn cpu_path_access_from_dbus(map: &HashMap<String, OwnedValue>) -> Option<CpuPathAccess> {
    let path = map
        .get(dbus_keys::CPU_PATH_PATH_KEY)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(|value| value.to_string())?;
    let readable = map
        .get(dbus_keys::CPU_PATH_READABLE_KEY)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false);
    let writable = map
        .get(dbus_keys::CPU_PATH_WRITABLE_KEY)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false);

    Some(CpuPathAccess {
        path,
        readable,
        writable,
    })
}

fn cpu_control_access_from_dbus(map: &HashMap<String, OwnedValue>) -> Option<CpuControlAccess> {
    let kind = map
        .get(dbus_keys::CPU_CONTROL_KIND_KEY)
        .and_then(|value| <&str>::try_from(value).ok())
        .and_then(CpuControlKind::parse)?;
    let status = map
        .get(dbus_keys::CPU_CONTROL_STATUS_KEY)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(CpuAccessState::parse)
        .unwrap_or(CpuAccessState::Unknown);
    let reason = map
        .get(dbus_keys::CPU_CONTROL_REASON_KEY)
        .and_then(|value| <&str>::try_from(value).ok())
        .unwrap_or_default()
        .to_string();
    let direct_write = map
        .get(dbus_keys::CPU_CONTROL_DIRECT_WRITE_KEY)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(status == CpuAccessState::Available);
    let privileged_write = map
        .get(dbus_keys::CPU_CONTROL_PRIVILEGED_WRITE_KEY)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false);
    let authorization = map
        .get(dbus_keys::CPU_CONTROL_AUTHORIZATION_KEY)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(CpuAuthorization::parse)
        .unwrap_or_default();
    let paths = map
        .get(dbus_keys::CPU_CONTROL_PATHS_KEY)
        .cloned()
        .and_then(|value| Vec::<HashMap<String, OwnedValue>>::try_from(value).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| cpu_path_access_from_dbus(&entry))
        .collect();

    Some(CpuControlAccess {
        kind,
        status,
        reason,
        direct_write,
        privileged_write,
        authorization,
        paths,
    })
}

fn cpu_caps_from_dbus(map: &HashMap<String, OwnedValue>) -> CpuCaps {
    fn b(map: &HashMap<String, OwnedValue>, key: &str) -> bool {
        map.get(key)
            .and_then(|v| bool::try_from(v).ok())
            .unwrap_or(false)
    }
    fn u32v(map: &HashMap<String, OwnedValue>, key: &str) -> Option<u32> {
        map.get(key)
            .and_then(u64_from_value)
            .and_then(|v| u32::try_from(v).ok())
    }
    fn s(map: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
        map.get(key)
            .and_then(|v| <&str>::try_from(v).ok())
            .map(|v| v.to_string())
    }
    fn vec_string(map: &HashMap<String, OwnedValue>, key: &str) -> Vec<String> {
        map.get(key)
            .cloned()
            .and_then(|v| Vec::<String>::try_from(v).ok())
            .unwrap_or_default()
    }

    CpuCaps {
        has_cpufreq: b(map, dbus_keys::cpu_caps::HAS_CPUFREQ),
        has_epp: b(map, dbus_keys::cpu_caps::HAS_EPP),
        has_boost_toggle: b(map, dbus_keys::cpu_caps::HAS_BOOST_TOGGLE),
        has_package_power: b(map, dbus_keys::cpu_caps::HAS_PACKAGE_POWER),
        policy_writable: b(map, dbus_keys::cpu_caps::POLICY_WRITABLE),
        has_min_freq_limit: b(map, dbus_keys::cpu_caps::HAS_MIN_FREQ_LIMIT),
        has_max_freq_limit: b(map, dbus_keys::cpu_caps::HAS_MAX_FREQ_LIMIT),
        has_governor: b(map, dbus_keys::cpu_caps::HAS_GOVERNOR),
        has_core_online: b(map, dbus_keys::cpu_caps::HAS_CORE_ONLINE),
        scaling_driver: s(map, dbus_keys::cpu_caps::SCALING_DRIVER),
        cpu_count: u32v(map, dbus_keys::cpu_caps::CPU_COUNT).unwrap_or(0),
        thread_count: u32v(map, dbus_keys::cpu_caps::THREAD_COUNT).unwrap_or(0),
        governor_choices: vec_string(map, dbus_keys::cpu_caps::GOVERNOR_CHOICES),
        epp_choices: vec_string(map, dbus_keys::cpu_caps::EPP_CHOICES),
        sysfs_paths: vec_string(map, dbus_keys::cpu_caps::SYSFS_PATHS),
        control_access: map
            .get(dbus_keys::CPU_CONTROL_ACCESS_KEY)
            .cloned()
            .and_then(|value| Vec::<HashMap<String, OwnedValue>>::try_from(value).ok())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| cpu_control_access_from_dbus(&entry))
            .collect(),
    }
}

fn setup_status_from_dbus(map: &HashMap<String, OwnedValue>) -> SetupStatus {
    fn string(map: &HashMap<String, OwnedValue>, key: &str) -> String {
        map.get(key)
            .and_then(|value| <&str>::try_from(value).ok())
            .unwrap_or_default()
            .to_string()
    }
    fn strings(map: &HashMap<String, OwnedValue>, key: &str) -> Vec<String> {
        map.get(key)
            .cloned()
            .and_then(|value| Vec::<String>::try_from(value).ok())
            .unwrap_or_default()
    }

    let dependencies = map
        .get(dbus_keys::SETUP_DEPENDENCIES_KEY)
        .cloned()
        .and_then(|value| Vec::<HashMap<String, OwnedValue>>::try_from(value).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| {
            Some(DependencyStatus {
                kind: DependencyKind::parse(&string(&entry, dbus_keys::SETUP_KIND_KEY))?,
                state: DependencyState::parse(&string(&entry, dbus_keys::SETUP_STATE_KEY)),
                summary: string(&entry, dbus_keys::SETUP_SUMMARY_KEY),
                required_for: strings(&entry, dbus_keys::SETUP_REQUIRED_FOR_KEY),
                evidence: strings(&entry, dbus_keys::SETUP_EVIDENCE_KEY),
            })
        })
        .collect();
    let permissions = map
        .get(dbus_keys::SETUP_PERMISSIONS_KEY)
        .cloned()
        .and_then(|value| Vec::<HashMap<String, OwnedValue>>::try_from(value).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| {
            Some(PermissionStatus {
                kind: PermissionKind::parse(&string(&entry, dbus_keys::SETUP_KIND_KEY))?,
                state: PermissionState::parse(&string(&entry, dbus_keys::SETUP_STATE_KEY)),
                summary: string(&entry, dbus_keys::SETUP_SUMMARY_KEY),
                paths: strings(&entry, dbus_keys::SETUP_PATHS_KEY),
            })
        })
        .collect();
    let issues = map
        .get(dbus_keys::SETUP_ISSUES_KEY)
        .cloned()
        .and_then(|value| Vec::<HashMap<String, OwnedValue>>::try_from(value).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|entry| SetupIssue {
            severity: SetupSeverity::parse(&string(&entry, dbus_keys::SETUP_SEVERITY_KEY)),
            title: string(&entry, dbus_keys::SETUP_TITLE_KEY),
            summary: string(&entry, dbus_keys::SETUP_SUMMARY_KEY),
            guidance: string(&entry, dbus_keys::SETUP_GUIDANCE_KEY),
        })
        .collect();

    SetupStatus {
        checked_at_ms: map
            .get(dbus_keys::setup::CHECKED_AT_MS)
            .and_then(u64_from_value)
            .unwrap_or_default(),
        dependencies,
        permissions,
        issues,
    }
}

fn privileged_status_from_dbus(map: &HashMap<String, OwnedValue>) -> PrivilegedStatus {
    use dbus_keys::privileged_status as keys;

    let boolean = |key| dbus_decode::boolean(map, key).unwrap_or(false);
    let text = |key| dbus_decode::string(map, key).unwrap_or_default();
    let categories = dbus_decode::strings(map, keys::CATEGORIES_AVAILABLE)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|value| PrivilegedCategory::parse(&value).ok())
        .collect();
    let version = text(keys::HELPER_VERSION);

    PrivilegedStatus {
        system_bus_connected: boolean(keys::SYSTEM_BUS_CONNECTED),
        privileged_helper_installed: boolean(keys::HELPER_INSTALLED),
        privileged_helper_reachable: boolean(keys::HELPER_REACHABLE),
        privileged_helper_compatible: boolean(keys::HELPER_COMPATIBLE),
        privileged_helper_version: (!version.is_empty()).then_some(version),
        polkit_available: boolean(keys::POLKIT_AVAILABLE),
        authorization_backend: text(keys::AUTHORIZATION_BACKEND),
        authorization_state: AuthorizationState::parse(&text(keys::AUTHORIZATION_STATE)),
        privileged_categories_available: categories,
    }
}

fn daemon_identity_from_dbus(
    map: &HashMap<String, OwnedValue>,
    expected_package_version: &str,
    expected_build_id: &str,
) -> DaemonIdentity {
    let api_version = map
        .get(dbus_keys::daemon_info::API_VERSION)
        .and_then(u64_from_value)
        .and_then(|value| u32::try_from(value).ok());
    let package_version = dbus_decode::string(map, dbus_keys::daemon_info::PACKAGE_VERSION);
    let build_id = dbus_decode::string(map, dbus_keys::daemon_info::BUILD_ID);
    let contract = rog_core::DaemonApiInfo::from_wire_fields(
        map.get(dbus_keys::daemon_info::API_VERSION)
            .and_then(u64_from_value),
        package_version.clone(),
        build_id.clone(),
    );
    let compatible = expected_build_id != "unknown"
        && contract.is_some_and(|info| {
            info.is_compatible_with(
                dbus_keys::DAEMON_API_VERSION,
                expected_package_version,
                expected_build_id,
            ) && info.build_id != "unknown"
        });
    let detail = if compatible {
        format!(
            "Session API v{} · service {} · build {} match this application.",
            dbus_keys::DAEMON_API_VERSION,
            expected_package_version,
            expected_build_id
        )
    } else {
        format!(
            "The running session service does not match this UI. It reports API {}, version {}, build {} (expected API {}, version {}, build {}). Restart the user session service after checking the recovery state.",
            api_version
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".to_string()),
            package_version.as_deref().unwrap_or("unknown"),
            build_id.as_deref().unwrap_or("unknown"),
            dbus_keys::DAEMON_API_VERSION,
            expected_package_version,
            expected_build_id
        )
    };

    DaemonIdentity {
        api_version,
        package_version,
        build_id,
        connected: true,
        compatible,
        detail,
    }
}

fn caps_from_dbus(map: &HashMap<String, OwnedValue>) -> DeviceCaps {
    let b = |key| dbus_decode::boolean(map, key).unwrap_or(false);

    DeviceCaps {
        has_profiles: b(dbus_keys::caps::HAS_PROFILES),
        has_fan_curves: b(dbus_keys::caps::HAS_FAN_CURVES),
        has_fan_reading: b(dbus_keys::caps::HAS_FAN_READING),
        has_charge_limit: b(dbus_keys::caps::HAS_CHARGE_LIMIT),
        has_gpu_modes: b(dbus_keys::caps::HAS_GPU_MODES),
        has_aura: b(dbus_keys::caps::HAS_AURA),
        has_kbd_backlight: b(dbus_keys::caps::HAS_KBD_BACKLIGHT),
        has_fan_manual_percent: b(dbus_keys::caps::HAS_FAN_MANUAL_PERCENT),
        has_fan_manual_rpm_target: b(dbus_keys::caps::HAS_FAN_MANUAL_RPM_TARGET),
        has_individual_fan_control: b(dbus_keys::caps::HAS_INDIVIDUAL_FAN_CONTROL),
        has_fan_sync_control: b(dbus_keys::caps::HAS_FAN_SYNC_CONTROL),
        has_fan_boost: b(dbus_keys::caps::HAS_FAN_BOOST),
        fan_count: dbus_decode::unsigned_u32(map, dbus_keys::caps::FAN_COUNT).unwrap_or(0),
        fan_backend: dbus_decode::string(map, dbus_keys::caps::FAN_BACKEND).unwrap_or_default(),
        lighting_backend: dbus_decode::string(map, dbus_keys::caps::LIGHTING_BACKEND)
            .unwrap_or_else(|| "none".to_string()),
        gpu_backend: dbus_decode::string(map, dbus_keys::caps::GPU_BACKEND)
            .unwrap_or_else(|| "none".to_string()),
        battery_limit_backend: dbus_decode::string(map, dbus_keys::caps::BATTERY_LIMIT_BACKEND)
            .unwrap_or_else(|| "none".to_string()),
        battery_limit_direct_write: b(dbus_keys::caps::BATTERY_LIMIT_DIRECT_WRITE),
        battery_limit_privileged_write: b(dbus_keys::caps::BATTERY_LIMIT_PRIVILEGED_WRITE),
        battery_limit_authorization: dbus_decode::string(
            map,
            dbus_keys::caps::BATTERY_LIMIT_AUTHORIZATION,
        )
        .unwrap_or_else(|| "not_required".to_string()),
        gpu_supported_modes: dbus_decode::strings(map, dbus_keys::caps::GPU_SUPPORTED_MODES)
            .unwrap_or_default(),
        gpu_external_authorization: dbus_decode::string(
            map,
            dbus_keys::caps::GPU_EXTERNAL_AUTHORIZATION,
        )
        .unwrap_or_else(|| "unavailable".to_string()),
        gpu_switch_state: dbus_decode::string(map, dbus_keys::caps::GPU_SWITCH_STATE)
            .map(|value| GpuSwitchState::parse(&value))
            .unwrap_or_default(),
        gpu_switch_hint: dbus_decode::string(map, dbus_keys::caps::GPU_SWITCH_HINT)
            .unwrap_or_default(),
        requires_logout_for_gpu_switch: b(dbus_keys::caps::REQUIRES_LOGOUT_FOR_GPU_SWITCH),
        requires_reboot_for_gpu_switch: b(dbus_keys::caps::REQUIRES_REBOOT_FOR_GPU_SWITCH),
        profile_access: feature_access_from_dbus(map, dbus_keys::PROFILE_ACCESS_PREFIX),
        charge_limit_access: feature_access_from_dbus(map, dbus_keys::CHARGE_LIMIT_ACCESS_PREFIX),
        gpu_mode_access: feature_access_from_dbus(map, dbus_keys::GPU_MODE_ACCESS_PREFIX),
        kbd_backlight_access: feature_access_from_dbus(map, dbus_keys::KBD_BACKLIGHT_ACCESS_PREFIX),
        endpoints: dbus_decode::strings(map, dbus_keys::caps::ENDPOINTS).unwrap_or_default(),
        notes: dbus_decode::strings(map, dbus_keys::caps::NOTES).unwrap_or_default(),
    }
}

fn feature_access_from_dbus(
    map: &HashMap<String, OwnedValue>,
    prefix: &str,
) -> FeatureAvailability {
    let status_key = dbus_keys::feature_access_status_key(prefix);
    let reason_key = dbus_keys::feature_access_reason_key(prefix);

    FeatureAvailability {
        status: map
            .get(&status_key)
            .and_then(|value| <&str>::try_from(value).ok())
            .map(FeatureAccessState::parse)
            .unwrap_or(FeatureAccessState::Unknown),
        reason: map
            .get(&reason_key)
            .and_then(|value| <&str>::try_from(value).ok())
            .unwrap_or_default()
            .to_string(),
    }
}

fn caps_text_from_dbus(map: HashMap<String, OwnedValue>) -> String {
    fn b(map: &HashMap<String, OwnedValue>, k: &str) -> Option<bool> {
        map.get(k).and_then(|v| bool::try_from(v).ok())
    }
    fn s(map: &HashMap<String, OwnedValue>, k: &str) -> Option<String> {
        map.get(k)
            .and_then(|v| <&str>::try_from(v).ok())
            .map(|v| v.to_string())
    }
    fn vec_string(map: &HashMap<String, OwnedValue>, k: &str) -> Option<Vec<String>> {
        map.get(k)
            .cloned()
            .and_then(|v| Vec::<String>::try_from(v).ok())
    }

    let mut lines = Vec::new();
    lines.push("Diagnostics".to_string());
    lines.push("".to_string());
    lines.push(format!(
        "Daemon API: {DAEMON_DBUS_NAME} {DAEMON_DBUS_PATH} ({DAEMON_DBUS_IFACE})"
    ));
    lines.push("".to_string());
    lines.push("DeviceCaps:".to_string());
    for (k, v) in [
        ("has_profiles", b(&map, "has_profiles")),
        ("has_fan_curves", b(&map, "has_fan_curves")),
        ("has_fan_reading", b(&map, "has_fan_reading")),
        ("has_fan_manual_percent", b(&map, "has_fan_manual_percent")),
        (
            "has_fan_manual_rpm_target",
            b(&map, "has_fan_manual_rpm_target"),
        ),
        (
            "has_individual_fan_control",
            b(&map, "has_individual_fan_control"),
        ),
        ("has_fan_sync_control", b(&map, "has_fan_sync_control")),
        ("has_fan_boost", b(&map, "has_fan_boost")),
        ("has_charge_limit", b(&map, "has_charge_limit")),
        ("has_gpu_modes", b(&map, "has_gpu_modes")),
        ("has_aura", b(&map, "has_aura")),
        ("has_kbd_backlight", b(&map, "has_kbd_backlight")),
        (
            "requires_logout_for_gpu_switch",
            b(&map, "requires_logout_for_gpu_switch"),
        ),
        (
            "requires_reboot_for_gpu_switch",
            b(&map, "requires_reboot_for_gpu_switch"),
        ),
    ] {
        let s = v
            .map(|v| v.to_string())
            .unwrap_or_else(|| "(n/a)".to_string());
        lines.push(format!("  {k}: {s}"));
    }
    if let Some(backend) = s(&map, "fan_backend") {
        lines.push(format!("  fan_backend: {backend}"));
    }
    for key in [
        "battery_limit_backend",
        "battery_limit_authorization",
        "gpu_backend",
        "gpu_external_authorization",
        "gpu_switch_state",
        "gpu_switch_hint",
    ] {
        if let Some(value) = s(&map, key) {
            lines.push(format!("  {key}: {value}"));
        }
    }
    for key in [
        "battery_limit_direct_write",
        "battery_limit_privileged_write",
    ] {
        if let Some(value) = b(&map, key) {
            lines.push(format!("  {key}: {value}"));
        }
    }
    if let Some(modes) = vec_string(&map, "gpu_supported_modes") {
        lines.push(format!("  gpu_supported_modes: {}", modes.join(", ")));
    }

    lines.push("".to_string());
    lines.push("Feature access:".to_string());
    for (label, prefix) in [
        ("profile", dbus_keys::PROFILE_ACCESS_PREFIX),
        ("charge_limit", dbus_keys::CHARGE_LIMIT_ACCESS_PREFIX),
        ("gpu_mode", dbus_keys::GPU_MODE_ACCESS_PREFIX),
        ("kbd_backlight", dbus_keys::KBD_BACKLIGHT_ACCESS_PREFIX),
    ] {
        let status = s(&map, &dbus_keys::feature_access_status_key(prefix))
            .unwrap_or_else(|| "unknown".to_string());
        let reason = s(&map, &dbus_keys::feature_access_reason_key(prefix))
            .unwrap_or_else(|| "(n/a)".to_string());
        lines.push(format!("  {label}: {status} ({reason})"));
    }

    if let Some(rows) = map
        .get(dbus_keys::caps::CONTROL_PRIVILEGE_MATRIX)
        .cloned()
        .and_then(|value| Vec::<HashMap<String, OwnedValue>>::try_from(value).ok())
    {
        lines.push("".to_string());
        lines.push("Control / privilege matrix:".to_string());
        for row in rows {
            let operation = s(&row, "operation").unwrap_or_else(|| "unknown".to_string());
            let backend = s(&row, "current_backend").unwrap_or_else(|| "none".to_string());
            let access = s(&row, "access").unwrap_or_else(|| "unknown".to_string());
            let supported = b(&row, "feature_supported").unwrap_or(false);
            let mapping_verified = b(&row, "mapping_verified").unwrap_or(false);
            let telemetry_available = b(&row, "telemetry_available").unwrap_or(false);
            let direct_writable = b(&row, "direct_writable").unwrap_or(false);
            let helper_ready = b(&row, "privileged_helper_ready").unwrap_or(false);
            let authorization =
                s(&row, "authorization_state").unwrap_or_else(|| "unknown".to_string());
            let can_apply = b(&row, "can_apply").unwrap_or(false);
            let reason = s(&row, "reason").unwrap_or_else(|| "unknown".to_string());
            let decision = s(&row, "implementation_decision").unwrap_or_default();
            lines.push(format!(
                "  {operation}: feature_supported={supported}, mapping_verified={mapping_verified}, telemetry_available={telemetry_available}, direct_writable={direct_writable}, privileged_helper_ready={helper_ready}, authorization_state={authorization}, can_apply={can_apply}, reason={reason}, backend={backend}, legacy_access={access}"
            ));
            if !decision.is_empty() {
                lines.push(format!("    decision: {decision}"));
            }
        }
    }

    if let Some(endpoints) = vec_string(&map, "endpoints") {
        lines.push("".to_string());
        lines.push("Endpoints:".to_string());
        for e in endpoints {
            lines.push(format!("  {e}"));
        }
    }

    if let Some(notes) = vec_string(&map, "notes") {
        lines.push("".to_string());
        lines.push("Notes:".to_string());
        for n in notes {
            lines.push(format!("  {n}"));
        }
    }

    lines.join("\n")
}

fn fan_diagnostics_text(telemetry: &TelemetrySnapshot) -> String {
    let mut lines = Vec::new();
    lines.push("Fan Diagnostics".to_string());
    lines.push("===============".to_string());

    let detected = telemetry.fan_rows.len();
    let sample_now_ms = now_ms();
    let reporting = telemetry
        .fan_rows
        .iter()
        .filter(|fan| fresh_telemetry_rpm(fan, sample_now_ms).is_some())
        .count();
    lines.push(format!("fan_inputs_detected: {detected}"));
    let nonzero = telemetry
        .fan_rows
        .iter()
        .filter(|fan| fresh_telemetry_rpm(fan, sample_now_ms).is_some_and(|rpm| rpm > 0))
        .count();
    lines.push(format!("readable_numeric_fan_inputs: {reporting}"));
    lines.push(format!("nonzero_fan_inputs: {nonzero}"));

    if telemetry.fan_rows.is_empty() {
        lines.push("".to_string());
        lines.push("No hwmon fan inputs are currently exposed on this platform.".to_string());
        return lines.join("\n");
    }

    lines.push("".to_string());
    lines.push("Detected fan mappings".to_string());
    lines.push("---------------------".to_string());
    for fan in &telemetry.fan_rows {
        lines.push(format!(
            "{}: {}",
            fan.display_label,
            fresh_telemetry_rpm(fan, sample_now_ms)
                .map(|rpm| format!("{rpm} rpm"))
                .unwrap_or_else(|| "Unknown/Unavailable".to_string())
        ));
        lines.push(format!("  stable_id: {}", text_or_unknown(&fan.stable_id)));
        lines.push(format!("  source: {}", text_or_unknown(&fan.source)));
        lines.push(format!("  sampled_at_ms: {}", fan.sampled_at_ms));
        lines.push(format!(
            "  freshness: {}",
            effective_telemetry_freshness(fan, sample_now_ms)
        ));
        lines.push(format!(
            "  telemetry_reason: {}",
            effective_telemetry_reason(fan, sample_now_ms)
        ));
        lines.push(format!(
            "  hwmon_device: {}",
            text_or_unknown(&fan.hwmon_device)
        ));
        lines.push(format!(
            "  hwmon_path: {}",
            text_or_unknown(&fan.hwmon_path)
        ));
        lines.push(format!(
            "  input_path: {}",
            text_or_unknown(&fan.input_path)
        ));
        lines.push(format!(
            "  raw_label: {}",
            fan.raw_label.as_deref().unwrap_or("(none)")
        ));
    }

    lines.join("\n")
}

fn fan_curve_preset(name: &str) -> Vec<(u8, u8)> {
    let preset = match name {
        "quiet" => FanCurvePreset::Quiet,
        "performance" => FanCurvePreset::Performance,
        _ => FanCurvePreset::Balanced,
    };
    preset
        .points()
        .into_iter()
        .map(|point| (point.temp_c, point.duty_percent))
        .collect()
}

fn automation_can_resume(state: &str) -> bool {
    matches!(state, "manual_override" | "blocked" | "error" | "failed")
}

fn validate_ui_fan_curve(points: &[(u8, u8)]) -> Result<(), String> {
    let curve = FanCurve {
        domain: FanDomain::Cpu,
        points: points
            .iter()
            .map(|(temp_c, duty_percent)| FanPoint {
                temp_c: *temp_c,
                duty_percent: *duty_percent,
            })
            .collect(),
    };
    curve
        .validate_safe(FanCurvePolicy::verified_asus_write())
        .map_err(|error| error.to_string())
}

fn fan_curve_apply_enabled(writable: bool, dirty: bool, valid: bool) -> bool {
    writable && dirty && valid
}

fn fan_curve_draft_is_dirty(points: &[(u8, u8)], baseline: Option<&[(u8, u8)]>) -> bool {
    baseline != Some(points)
}

fn fan_curve_points_from_readback(readback: &FanCurveReadback) -> Option<Vec<(u8, u8)>> {
    if readback.curve.points.len() != 8 || readback.raw_pwm.len() != 8 {
        return None;
    }
    Some(
        readback
            .curve
            .points
            .iter()
            .map(|point| (point.temp_c, point.duty_percent))
            .collect(),
    )
}

fn fan_curve_access_label(fan: Option<&FanInfo>) -> String {
    let Some(fan) = fan else {
        return "Unsupported · no verified fan-curve channel is mapped".to_string();
    };
    match &fan.fan_write_policy.state {
        FanWriteSupportState::Unverified => format!(
            "Unverified · custom Apply is blocked. {}",
            fan.fan_write_policy.explanation
        ),
        FanWriteSupportState::Unsupported => format!(
            "Unsupported · custom Apply is blocked. {}",
            fan.fan_write_policy.explanation
        ),
        FanWriteSupportState::ReadOnly if !fan.fan_write_policy.custom_curve_authorized => {
            format!("Read only · {}", fan.fan_write_policy.explanation)
        }
        _ => match fan.access_state.as_str() {
            "direct" if fan.controllable => {
                "Direct curve control is available; the UI remains unprivileged.".to_string()
            }
            "curve_control_available" if fan.controllable => {
                "Authorized curve control is available for this session.".to_string()
            }
            "authorization_required" => {
                "Authorization required · PolicyKit is requested only when Apply is pressed."
                    .to_string()
            }
            "authorization_denied" => {
                "Authorization denied · the draft is retained; Apply may be retried.".to_string()
            }
            "helper_missing" => {
                "Privileged helper missing · curve readback remains available, writes are unavailable."
                .to_string()
            }
            "unsafe_read_only" => {
                "Unsafe or unverified mapping · this fan is read-only.".to_string()
            }
            "telemetry_only" | "read_only" => {
                "Telemetry only · RPM is visible, but this channel has no verified curve write route."
                    .to_string()
            }
            _ if fan.supports_curve && fan.curve_readback.is_some() => {
                "Curve is readable but currently read-only.".to_string()
            }
            _ if fan.supports_curve => {
                "Curve capability reported; write access is unavailable.".to_string()
            }
            _ => "Unsupported · this fan has no verified curve capability.".to_string(),
        },
    }
}

fn fan_curve_draft_editable(fan: &FanInfo) -> bool {
    fan.fan_write_policy.abi_detected
}

fn fan_curve_import_available(fan: &FanInfo) -> bool {
    fan.curve_readback.is_some()
}

fn fan_curve_apply_authorized(fan: &FanInfo) -> bool {
    fan.fan_write_policy.custom_curve_authorized && fan.controllable
}

fn fan_auto_recovery_available(fan: &FanInfo) -> bool {
    fan.supports_auto && fan.fan_write_policy.recovery_available
}

fn fan_auto_status_text(state: &FanState) -> &'static str {
    let Some(guardian) = state
        .guardian_status
        .as_ref()
        .filter(|status| status.available)
    else {
        return "Recovery status is unavailable. Auto actions are disabled.";
    };
    if guardian.recovery_armed {
        return "Guardian recovery is armed, but no verified Auto recovery channel is available.";
    }
    if rog_core::asus_auto_request_is_reported_noop(&state.fans, None) {
        return "Driver reports Auto for all recognized channels. Firmware state is unverified, and no routine Auto action is needed.";
    }
    "Routine Auto actions are disabled. Emergency recovery is marker-scoped."
}

fn fan_auto_action_available(
    fans: &[FanInfo],
    target: Option<&str>,
    guardian: Option<&rog_core::FanGuardianStatus>,
) -> bool {
    let Some(guardian) = guardian.filter(|status| status.available) else {
        return false;
    };
    if !guardian.recovery_armed || guardian.state != "recovery_required" {
        return false;
    }
    target.map_or_else(
        || fans.iter().any(fan_auto_recovery_available),
        |id| {
            fans.iter()
                .any(|fan| fan.id == id && fan_auto_recovery_available(fan))
        },
    )
}

fn fan_boost_recovery_available(state: &FanState) -> bool {
    matches!(state.mode, FanControlMode::FullSpeedBoost)
        && fan_auto_action_available(&state.fans, None, state.guardian_status.as_ref())
}

fn fan_curve_tab_available(fans: &[FanInfo], fan_id: &str) -> bool {
    matches!(fan_id, "asus-wmi:cpu" | "asus-wmi:gpu" | "asus-wmi:mid")
        && fans
            .iter()
            .any(|fan| fan.id == fan_id && fan.fan_write_policy.abi_detected)
}

fn profile_fan_role_available(
    fans: &[FanInfo],
    role: rog_core::ProfileFanRole,
    curve: bool,
) -> bool {
    let id = match role {
        rog_core::ProfileFanRole::Cpu => "asus-wmi:cpu",
        rog_core::ProfileFanRole::Gpu => "asus-wmi:gpu",
        rog_core::ProfileFanRole::Mid => "asus-wmi:mid",
    };
    fans.iter().any(|fan| {
        fan.id == id
            && if curve {
                fan.fan_write_policy.abi_detected
            } else {
                fan_auto_recovery_available(fan)
            }
    })
}

fn fan_preset_label(name: &str) -> &'static str {
    match name {
        "quiet" => FanCurvePreset::Quiet.label(),
        "performance" => FanCurvePreset::Performance.label(),
        _ => FanCurvePreset::Balanced.label(),
    }
}

fn fan_curve_points_text(points: &[(u8, u8)]) -> String {
    points
        .iter()
        .enumerate()
        .map(|(index, (temp_c, duty))| format!("{}: {temp_c}C / {duty}%", index + 1))
        .collect::<Vec<_>>()
        .join("   ")
}

fn fan_state_diagnostics_text(state: &FanState) -> String {
    let mut lines = Vec::new();
    lines.push("Fan Control Diagnostics".to_string());
    lines.push("=======================".to_string());
    lines.push(format!("backend: {}", state.caps.fan_backend));
    lines.push(format!("fan_count: {}", state.caps.fan_count));
    lines.push(format!(
        "fan_mapping_confidence: {}",
        state.caps.fan_mapping_confidence.as_str()
    ));
    lines.push(format!("mode: {}", fan_mode_label_text(state.mode)));
    lines.push(format!("sync_enabled: {}", state.sync_enabled));
    lines.push(format!(
        "manual_percent: {}",
        state.caps.has_fan_manual_percent
    ));
    lines.push(format!(
        "manual_rpm_target: {}",
        state.caps.has_fan_manual_rpm_target
    ));
    lines.push(format!("curves: {}", state.caps.has_fan_curves));
    lines.push(format!(
        "fan_curve_readable: {}",
        state.caps.fan_curve_readable
    ));
    lines.push(format!(
        "fan_curve_writable: {}",
        state.caps.fan_curve_writable
    ));
    append_fan_write_policy_diagnostics(&mut lines, "", &state.caps.fan_write_policy);
    lines.push(format!("boost: {}", state.caps.has_fan_boost));
    if let Some(until) = state.active_boost_until_ms {
        let remaining = until.saturating_sub(now_ms()) / 1000;
        lines.push(format!("boost_remaining_seconds: {remaining}"));
    }
    if let Some(action) = &state.last_action {
        lines.push(format!("last_action: {action}"));
    }

    lines.push(String::new());
    lines.push("Fans".to_string());
    lines.push("----".to_string());
    if state.fans.is_empty() {
        lines.push("No fan sensors are exposed by the active backend.".to_string());
    }
    for fan in &state.fans {
        let sample_now_ms = now_ms();
        let fresh_rpm = fresh_fan_rpm(fan, sample_now_ms);
        let sample_stale = fan.sampled_at_ms > 0
            && sample_now_ms.saturating_sub(fan.sampled_at_ms) > FAN_SAMPLE_MAX_AGE_MS;
        lines.push(format!(
            "{} [{}]: {}",
            fan.label,
            fan.id,
            fresh_rpm
                .map(|rpm| format!("{rpm} rpm"))
                .unwrap_or_else(|| "RPM Unknown/Unavailable".to_string())
        ));
        lines.push(format!("  telemetry_source: {}", fan.telemetry_source));
        lines.push(format!("  sampled_at_ms: {}", fan.sampled_at_ms));
        lines.push(format!(
            "  freshness: {}",
            if sample_stale {
                "stale"
            } else {
                &fan.freshness
            }
        ));
        lines.push(format!(
            "  telemetry_reason: {}",
            if sample_stale && fan.rpm_readable {
                "stale_sample"
            } else {
                &fan.telemetry_reason
            }
        ));
        lines.push(format!(
            "  percent: {}",
            fan.current_percent
                .map(|percent| format!("{percent}%"))
                .unwrap_or_else(|| "(not reported)".to_string())
        ));
        lines.push(format!(
            "  backend: {}; mapping: {}; controllable: {}; manual_percent: {}; rpm_target: {}; curve: {}; auto: {}",
            fan.backend,
            fan.mapping_confidence.as_str(),
            fan.controllable,
            fan.supports_manual_percent,
            fan.supports_manual_rpm_target,
            fan.supports_curve,
            fan.supports_auto
        ));
        lines.push(format!(
            "  direct_write: {}; helper_ready: {}; authorization: {}; rollback_available: {}",
            fan.direct_write, fan.privileged_write, fan.authorization, fan.rollback_available
        ));
        append_fan_write_policy_diagnostics(&mut lines, "  ", &fan.fan_write_policy);
        if let Some(readback) = &fan.curve_readback {
            lines.push(format!(
                "  current_curve: source=backend_current, enable_mode={}, points={}",
                readback.enable_mode,
                readback
                    .curve
                    .points
                    .iter()
                    .zip(&readback.raw_pwm)
                    .map(|(point, raw)| format!(
                        "{}C/{}%[raw={raw}]",
                        point.temp_c, point.duty_percent
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        lines.push(format!(
            "  rpm_readable: {}; pwm_endpoint_verified: {}; direct_write: {}; privileged_write: {}; authorization: {}; access: {}",
            fresh_rpm.is_some(),
            fan.pwm_endpoint_verified,
            fan.direct_write,
            fan.privileged_write,
            fan.authorization,
            fan.access_state,
        ));
        if !fan.endpoints.is_empty() {
            lines.push(format!("  endpoints: {}", fan.endpoints.join(", ")));
        }
        for note in &fan.notes {
            lines.push(format!("  note: {note}"));
        }
        for warning in &fan.warnings {
            lines.push(format!("  warning: {warning}"));
        }
    }
    if !state.caps.endpoints.is_empty() {
        lines.push(String::new());
        lines.push("Candidate endpoints".to_string());
        lines.push("-------------------".to_string());
        for endpoint in &state.caps.endpoints {
            lines.push(format!("- {endpoint}"));
        }
    }
    if !state.caps.notes.is_empty() {
        lines.push(String::new());
        lines.push("Capability notes".to_string());
        lines.push("----------------".to_string());
        for note in &state.caps.notes {
            lines.push(format!("- {note}"));
        }
    }
    if !state.caps.warnings.is_empty() {
        lines.push(String::new());
        lines.push("Warnings".to_string());
        lines.push("--------".to_string());
        for warning in &state.caps.warnings {
            lines.push(format!("- {warning}"));
        }
    }
    lines.join("\n")
}

fn append_fan_write_policy_diagnostics(
    lines: &mut Vec<String>,
    prefix: &str,
    policy: &FanWritePolicyDecision,
) {
    lines.push(format!(
        "{prefix}curve_abi_detected: {}",
        policy.abi_detected
    ));
    lines.push(format!("{prefix}curve_readable: {}", policy.curve_readable));
    lines.push(format!(
        "{prefix}backend_writable: {}",
        policy.backend_writable
    ));
    lines.push(format!("{prefix}helper_ready: {}", policy.helper_ready));
    lines.push(format!(
        "{prefix}physical_validation_recorded: {}",
        policy.physical_validation_recorded
    ));
    lines.push(format!(
        "{prefix}custom_curve_authorized: {}",
        policy.custom_curve_authorized
    ));
    lines.push(format!(
        "{prefix}recovery_available: {}",
        policy.recovery_available
    ));
    if let (Some(temp), Some(duty)) = (
        policy.high_temperature_c,
        policy.high_temperature_minimum_duty_percent,
    ) {
        lines.push(format!(
            "{prefix}validated_high_temperature_floor: {duty}% at {temp}C"
        ));
    }
    if let (Some(temp), Some(duty)) = (policy.terminal_temperature_c, policy.terminal_duty_percent)
    {
        lines.push(format!(
            "{prefix}validated_terminal_requirement: {duty}% at {temp}C"
        ));
    }
    lines.push(format!(
        "{prefix}write_support_state: {}",
        policy.state.as_str()
    ));
    lines.push(format!("{prefix}write_support_reason: {}", policy.reason));
    lines.push(format!(
        "{prefix}write_support_explanation: {}",
        policy.explanation
    ));
}

fn fan_mode_label_text(mode: FanControlMode) -> &'static str {
    match mode {
        FanControlMode::Auto => "Driver-reported Auto / BIOS (firmware unverified)",
        FanControlMode::ManualPercent => "Manual Percentage",
        FanControlMode::ManualRpmTarget => "Manual RPM Target",
        FanControlMode::Curve => "Custom Curve",
        FanControlMode::FullSpeedBoost => "Full Speed Boost",
        FanControlMode::Unsupported => "Unsupported",
        FanControlMode::ReadOnly => "Read-only",
    }
}

fn fan_guardian_summary(state: &FanState, selected: Option<&FanInfo>) -> String {
    let Some(guardian) = state.guardian_status.as_ref() else {
        return "Thermal Guardian: status unavailable\nCurrent mode: unknown\nRecovery state: unknown".to_string();
    };
    if !guardian.available {
        return "Thermal Guardian: unavailable\nCurrent mode: unknown\nRecovery state: unavailable"
            .to_string();
    }
    let control_state = match guardian.state.as_str() {
        "unarmed" => "No active custom curve · driver-reported mode is shown below; firmware state is unverified",
        "driver_reported_auto" => "Driver reported Auto · firmware state unverified",
        "custom_active" => "Custom curve active · guardian reports active",
        "monitoring_degraded" => "Monitoring degraded · recovery pending",
        "recovery_required" | "recovering" => "Recovery in progress",
        "recovery_failed" | "locked_out" => "Recovery failed · custom writes locked out",
        "applying" => "Curve apply in progress",
        "validation_required" => "Validation required",
        "custom_draft" => "Local draft only",
        _ => "Unknown",
    };
    let recovery_ready = selected
        .map(|fan| fan.fan_write_policy.recovery_available)
        .unwrap_or_else(|| {
            state
                .fans
                .iter()
                .any(|fan| fan.fan_write_policy.recovery_available)
        });
    let recovery = if recovery_ready {
        "Available"
    } else {
        "Unavailable"
    };
    let validation = if selected.is_some_and(|fan| fan.fan_write_policy.custom_curve_authorized) {
        "Approved"
    } else {
        "Required · custom Apply blocked"
    };
    let last_recovery = match guardian.last_recovery_result.as_str() {
        "driver_reported_auto" => "Driver reported Auto · firmware response unverified",
        "failed_marker_retained" => "Failed · marker retained",
        "not_run" => "Not run",
        _ => "Unknown",
    };
    let marker = if guardian.recovery_armed {
        "Armed"
    } else {
        "Not armed"
    };
    let driver_mode = selected
        .and_then(|fan| fan.curve_readback.as_ref())
        .map(|readback| match readback.enable_mode {
            2 => "Driver-reported Auto; firmware state unverified",
            1 => "Driver reports custom curve mode",
            _ => "Driver mode is unknown or unsupported",
        })
        .unwrap_or("Driver mode readback unavailable");
    format!(
        "Thermal Guardian: Available\nGuardian state: {control_state}\nSelected channel: {driver_mode}\nSensor collection is recent; hardware sample age is unavailable from this backend\nRecovery marker: {marker}\nRecovery attempts: {}\nAuto recovery route: {recovery}\nPhysical validation: {validation}\nLast recovery: {last_recovery}",
        guardian.recovery_attempts
    )
}

fn fan_banner_title(state: &FanState) -> String {
    if state.fans.is_empty() {
        "No fan telemetry exposed by the current backend".to_string()
    } else if !state.caps.has_individual_fan_control {
        "Fan RPM telemetry is available, but controls are read-only".to_string()
    } else if !state.caps.warnings.is_empty() {
        "Some fan endpoints are read-only or uncertain".to_string()
    } else {
        "Fan controls available for supported hardware".to_string()
    }
}

fn fan_sync_subtitle(state: &FanState) -> String {
    if state.caps.has_fan_sync_control {
        "One manual percentage or boost action applies to all controllable fans; read-only fans stay visible.".to_string()
    } else if state.caps.fan_count <= 1 {
        "Sync is useful only when more than one controllable fan is detected.".to_string()
    } else {
        "No multiple writable fan controls were confirmed by the daemon.".to_string()
    }
}

fn fan_manual_subtitle(state: &FanState) -> String {
    if state.caps.has_fan_manual_percent {
        "Set a percentage duty value. Current RPM is telemetry, not a promised target.".to_string()
    } else if state.caps.has_fan_reading {
        "RPM telemetry is available, but no writable PWM control was confirmed.".to_string()
    } else {
        "No fan RPM or writable PWM endpoint is exposed by the active backend.".to_string()
    }
}

fn fan_boost_subtitle(state: &FanState) -> String {
    if let Some(until) = state.active_boost_until_ms {
        let remaining = until.saturating_sub(now_ms()) / 1000;
        return format!("Boost active; about {remaining}s remaining before Auto restore.");
    }
    if state.caps.has_fan_boost {
        "Temporarily set controllable fans to 100%, then restore Auto/BIOS mode.".to_string()
    } else {
        "Boost needs writable manual percentage fan control.".to_string()
    }
}

fn fans_status_pill(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("fans-status-pill");
    label.set_xalign(0.5);
    label.set_wrap(false);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label
}

fn build_fans_gauge_card(gauge: &TempGauge) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("fans-gauge-card");
    root.add_css_class("fans-gauge-card-large");
    root.set_hexpand(true);
    root.append(gauge.widget());
    root
}

fn build_fan_visual_slot() -> FanVisualSlot {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.add_css_class("fan-visual-card");
    root.add_css_class("fan-rotor-card");
    root.set_hexpand(true);

    let rotor = FanRotor::new(false);
    let label = gtk::Label::new(Some("Fan"));
    label.add_css_class("fan-rpm-label");
    label.set_xalign(0.5);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let rpm = gtk::Label::new(Some("-- RPM"));
    rpm.add_css_class("fan-rpm-large");
    rpm.set_xalign(0.5);
    let status = gtk::Label::new(Some("Telemetry"));
    status.add_css_class("fans-status-pill");
    status.set_xalign(0.5);

    root.append(rotor.widget());
    root.append(&rpm);
    root.append(&label);
    root.append(&status);

    FanVisualSlot {
        root,
        rotor,
        label,
        rpm,
        status,
    }
}

fn build_fan_card_slot() -> FanCardSlot {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.add_css_class("fan-card");
    root.set_hexpand(true);

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let rotor = FanRotor::new(true);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 5);
    text.set_hexpand(true);

    let title = gtk::Label::new(Some("Fan"));
    title.add_css_class("title-3");
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let id = gtk::Label::new(Some("hwmon"));
    id.add_css_class("dim-label");
    id.add_css_class("monospace");
    id.set_xalign(0.0);
    id.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let rpm = gtk::Label::new(Some("-- RPM"));
    rpm.add_css_class("fan-rpm-large");
    rpm.set_xalign(0.0);
    let percent = gtk::Label::new(Some("Fan speed percentage not reported by backend"));
    percent.add_css_class("dim-label");
    percent.set_xalign(0.0);
    percent.set_wrap(true);
    let status = gtk::Label::new(Some("Telemetry only"));
    status.add_css_class("fans-status-pill");
    status.set_xalign(0.0);
    let backend = gtk::Label::new(Some("backend"));
    backend.add_css_class("dim-label");
    backend.set_xalign(0.0);
    backend.set_wrap(true);

    text.append(&title);
    text.append(&id);
    text.append(&rpm);
    text.append(&percent);
    text.append(&status);
    text.append(&backend);
    top.append(rotor.widget());
    top.append(&text);

    let details = gtk::Label::new(Some(""));
    details.add_css_class("dim-label");
    details.add_css_class("monospace");
    details.set_xalign(0.0);
    details.set_wrap(true);
    let details_expander = gtk::Expander::new(Some("Endpoint details"));
    details_expander.set_expanded(false);
    details_expander.set_child(Some(&details));

    let warning = gtk::Label::new(Some(""));
    warning.add_css_class("fan-warning-text");
    warning.set_xalign(0.0);
    warning.set_wrap(true);
    warning.set_visible(false);

    root.append(&top);
    root.append(&warning);
    root.append(&details_expander);
    root.set_visible(false);

    FanCardSlot {
        root,
        rotor,
        title,
        id,
        rpm,
        percent,
        status,
        backend,
        details,
        warning,
    }
}

fn fan_display_priority(id: &str) -> u8 {
    match id {
        "asus-wmi:cpu" => 0,
        "asus-wmi:gpu" => 1,
        "asus-wmi:mid" => 2,
        _ => 3,
    }
}

fn fan_mapping_status(mapped_asus_channels: usize, additional_unverified: bool) -> String {
    if additional_unverified {
        "Additional sensor identity unverified".to_string()
    } else {
        format!("ASUS channel mappings: {mapped_asus_channels}/3 verified")
    }
}

fn update_fan_visual_slots(slots: &[FanVisualSlot], fans: &[FanInfo]) {
    let mut ordered = fans.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|fan| fan_display_priority(&fan.id));
    for (idx, slot) in slots.iter().enumerate() {
        if let Some(fan) = ordered.get(idx) {
            slot.root.set_visible(true);
            slot.label.set_text(&fan.label);
            slot.rpm.set_text(&fan_rpm_text(fan, now_ms()));
            slot.status.set_text(fan_status_text(fan));
            update_status_pill_class(&slot.status, fan);
            slot.rotor
                .set_state(fresh_fan_rpm(fan, now_ms()), rotor_status(fan));
            slot.root.set_tooltip_text(Some(&fan_card_tooltip(fan)));
        } else {
            slot.root.set_visible(false);
            slot.rotor.set_state(None, RotorStatus::ReadOnly);
        }
    }
}

fn update_fan_card_slots(slots: &[FanCardSlot], fans: &[FanInfo]) {
    let mut ordered = fans.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|fan| fan_display_priority(&fan.id));
    for (idx, slot) in slots.iter().enumerate() {
        if let Some(fan) = ordered.get(idx) {
            slot.root.set_visible(true);
            slot.title.set_text(if fan.pwm_endpoint_verified {
                &fan.label
            } else {
                "Additional sensor · identity unverified"
            });
            slot.id.set_text(&fan.id);
            slot.rpm.set_text(&fan_rpm_text(fan, now_ms()));
            slot.percent.set_text(
                &fan.current_percent
                    .map(|percent| format!("Backend-reported speed: {percent}%"))
                    .unwrap_or_else(|| "Fan speed percentage not reported by backend".to_string()),
            );
            slot.status.set_text(fan_status_text(fan));
            update_status_pill_class(&slot.status, fan);
            slot.backend.set_text(&format!(
                "Support: {} · Backend: {}",
                if fan.pwm_endpoint_verified {
                    "verified fan-curve mapping"
                } else {
                    "telemetry only; mapping unverified"
                },
                fan.backend
            ));
            slot.details.set_text(&fan_endpoint_details(fan));
            let warning_text = fan_warning_text(fan);
            slot.warning.set_text(&warning_text);
            slot.warning.set_visible(!warning_text.is_empty());
            slot.rotor
                .set_state(fresh_fan_rpm(fan, now_ms()), rotor_status(fan));
            slot.root.set_tooltip_text(Some(&fan_card_tooltip(fan)));
            slot.root.remove_css_class("fan-card-read-only");
            slot.root.remove_css_class("fan-card-controllable");
            if fan_access_is_authorized(fan) {
                slot.root.add_css_class("fan-card-controllable");
            } else {
                slot.root.add_css_class("fan-card-read-only");
            }
        } else {
            slot.root.set_visible(false);
            slot.rotor.set_state(None, RotorStatus::ReadOnly);
        }
    }
}

const FAN_SAMPLE_MAX_AGE_MS: u64 = 5_000;

fn fresh_telemetry_rpm(fan: &FanTelemetry, now_ms: u64) -> Option<u32> {
    let age = now_ms.saturating_sub(fan.sampled_at_ms);
    (fan.telemetry_available
        && fan.freshness == "fresh"
        && fan.sampled_at_ms > 0
        && age <= FAN_SAMPLE_MAX_AGE_MS)
        .then_some(fan.rpm)
        .flatten()
}

fn effective_telemetry_freshness(fan: &FanTelemetry, now_ms: u64) -> &str {
    if fan.sampled_at_ms > 0 && now_ms.saturating_sub(fan.sampled_at_ms) > FAN_SAMPLE_MAX_AGE_MS {
        "stale"
    } else {
        text_or_unknown(&fan.freshness)
    }
}

fn effective_telemetry_reason(fan: &FanTelemetry, now_ms: u64) -> &str {
    if fan.telemetry_available
        && fan.sampled_at_ms > 0
        && now_ms.saturating_sub(fan.sampled_at_ms) > FAN_SAMPLE_MAX_AGE_MS
    {
        "stale_sample"
    } else {
        text_or_unknown(&fan.telemetry_reason)
    }
}

fn fresh_fan_rpm(fan: &FanInfo, now_ms: u64) -> Option<u32> {
    let age = now_ms.saturating_sub(fan.sampled_at_ms);
    (fan.rpm_readable
        && fan.freshness == "fresh"
        && fan.sampled_at_ms > 0
        && age <= FAN_SAMPLE_MAX_AGE_MS)
        .then_some(fan.current_rpm)
        .flatten()
}

fn fan_rpm_text(fan: &FanInfo, now_ms: u64) -> String {
    fresh_fan_rpm(fan, now_ms)
        .map(|rpm| format!("{rpm} RPM"))
        .unwrap_or_else(|| "Unknown RPM".to_string())
}

fn fan_status_text(fan: &FanInfo) -> &'static str {
    if fan_mapping_uncertain(fan) {
        "Mapping uncertain"
    } else {
        match fan.access_state.as_str() {
            "direct" => "Direct access",
            "curve_control_available" => "Authorized",
            "authorization_required" => "Authentication required",
            "authorization_denied" => "Authorization denied",
            "helper_missing" => "Privileged helper missing",
            "unsafe_read_only" | "read_only" | "telemetry_only" => "Telemetry only",
            _ if fan.current_rpm.is_some() => "Telemetry only",
            _ => "Unavailable",
        }
    }
}

fn fan_access_is_authorized(fan: &FanInfo) -> bool {
    matches!(
        fan.access_state.as_str(),
        "direct" | "curve_control_available"
    )
}

fn rotor_status(fan: &FanInfo) -> RotorStatus {
    if fan.current_rpm.is_none() {
        RotorStatus::Error
    } else if fan_mapping_uncertain(fan) {
        RotorStatus::Warning
    } else if fan_access_is_authorized(fan) {
        RotorStatus::Controllable
    } else if fan.backend.contains("read-only") {
        RotorStatus::ReadOnly
    } else {
        RotorStatus::Telemetry
    }
}

fn fan_mapping_uncertain(fan: &FanInfo) -> bool {
    fan.mapping_confidence != FanMappingConfidence::HardwareLabel
}

fn fan_warning_text(fan: &FanInfo) -> String {
    fan.warnings
        .iter()
        .chain(fan.notes.iter())
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

fn fan_endpoint_details(fan: &FanInfo) -> String {
    let mut lines = Vec::new();
    lines.push(format!("id: {}", fan.id));
    lines.push(format!("backend: {}", fan.backend));
    lines.push(format!("telemetry_source: {}", fan.telemetry_source));
    lines.push(format!("sampled_at_ms: {}", fan.sampled_at_ms));
    let stale =
        fan.sampled_at_ms > 0 && now_ms().saturating_sub(fan.sampled_at_ms) > FAN_SAMPLE_MAX_AGE_MS;
    lines.push(format!(
        "freshness: {}",
        if stale { "stale" } else { &fan.freshness }
    ));
    lines.push(format!(
        "telemetry_reason: {}",
        if stale && fan.rpm_readable {
            "stale_sample"
        } else {
            &fan.telemetry_reason
        }
    ));
    lines.push(format!(
        "manual_percent: {}; rpm_target: {}; curve: {}; auto: {}",
        fan.supports_manual_percent,
        fan.supports_manual_rpm_target,
        fan.supports_curve,
        fan.supports_auto
    ));
    lines.push(format!(
        "percent: {}",
        fan.current_percent
            .map(|percent| format!("{percent}%"))
            .unwrap_or_else(|| "not reported".to_string())
    ));
    if !fan.endpoints.is_empty() {
        lines.push("endpoints:".to_string());
        lines.extend(fan.endpoints.iter().map(|endpoint| format!("  {endpoint}")));
    }
    lines.join("\n")
}

fn fan_card_tooltip(fan: &FanInfo) -> String {
    if fan_access_is_authorized(fan) {
        format!("{} is controllable through {}.", fan.label, fan.backend)
    } else {
        format!(
            "{} access: {}. RPM telemetry: {}.",
            fan.label,
            fan_status_text(fan),
            if fresh_fan_rpm(fan, now_ms()).is_some() {
                "fresh numeric sample"
            } else {
                "Unknown/Unavailable"
            }
        )
    }
}

fn update_status_pill_class(label: &gtk::Label, fan: &FanInfo) {
    label.remove_css_class("fans-status-pill-read-only");
    label.remove_css_class("fans-status-pill-controllable");
    label.remove_css_class("fans-status-pill-warning");
    label.remove_css_class("fans-status-pill-error");
    if fan.current_rpm.is_none() {
        label.add_css_class("fans-status-pill-error");
    } else if fan_mapping_uncertain(fan) {
        label.add_css_class("fans-status-pill-warning");
    } else if fan_access_is_authorized(fan) {
        label.add_css_class("fans-status-pill-controllable");
    } else {
        label.add_css_class("fans-status-pill-read-only");
    }
}

fn update_backend_pill_class(label: &gtk::Label, backend: &str) {
    label.remove_css_class("fans-status-pill-read-only");
    label.remove_css_class("fans-status-pill-controllable");
    label.remove_css_class("fans-status-pill-error");
    let backend = backend.to_ascii_lowercase();
    if backend.contains("read") {
        label.add_css_class("fans-status-pill-read-only");
    } else if backend.contains("unsupported") {
        label.add_css_class("fans-status-pill-error");
    } else {
        label.add_css_class("fans-status-pill-controllable");
    }
}

fn fan_controls_hint(state: &FanState) -> String {
    if state
        .fans
        .iter()
        .any(|fan| fan.access_state == "authorization_required")
    {
        "Administrator access required for fan control. Authentication starts only when Apply is used. Auto/BIOS restore remains available.".to_string()
    } else if state
        .fans
        .iter()
        .any(|fan| fan.access_state == "authorization_denied")
    {
        "Administrator authorization was denied. RPM telemetry remains available.".to_string()
    } else if state.caps.has_fan_manual_percent
        || state.caps.has_fan_boost
        || state.caps.fan_curve_writable
    {
        "Writable fan-control support was detected. Use these controls carefully; Auto/BIOS restore remains available.".to_string()
    } else if state.fans.iter().any(|fan| {
        fan.fan_write_policy.abi_detected
            && matches!(
                fan.fan_write_policy.reason.as_str(),
                "no_exact_validation_record" | "record_not_approved"
            )
    }) {
        "The ASUS fan-curve interface is detected and readable. Custom Apply remains blocked until this exact hardware configuration has approved physical validation.".to_string()
    } else if state.caps.has_fan_reading {
        "Fan RPM is telemetry only. No verified writable fan-control backend is available."
            .to_string()
    } else {
        "No fan telemetry or writable fan-control backend is exposed by the current system."
            .to_string()
    }
}

fn lighting_diagnostics_text(lighting: &LightingInfo) -> String {
    if let Some(details) = lighting.diagnostics_details.as_deref() {
        if !details.trim().is_empty() {
            return details.to_string();
        }
    }

    let mut lines = Vec::new();
    lines.push("Lighting Diagnostics".to_string());
    lines.push("====================".to_string());
    lines.push(format!("backend: {}", lighting.backend));
    lines.push(format!("backend_kind: {}", lighting.backend_kind));
    lines.push(format!("device: {}", lighting.device));
    lines.push(format!(
        "brightness: {}/{}",
        lighting.brightness, lighting.max_brightness
    ));
    lines.push(format!("mode: {}", lighting.mode));
    lines.push(format!(
        "supported_modes: {}",
        if lighting.supported_modes.is_empty() {
            "(not reported)".to_string()
        } else {
            lighting.supported_modes.join(", ")
        }
    ));
    lines.push(format!(
        "supports_brightness: {}",
        lighting.supports_brightness
    ));
    lines.push(format!("supports_modes: {}", lighting.supports_modes));
    lines.push(format!("supports_rgb: {}", lighting.supports_rgb));
    lines.push(format!("supports_argb: {}", lighting.supports_argb));
    lines.push(format!("supports_zones: {}", lighting.supports_zones));
    lines.push(format!("supports_per_key: {}", lighting.supports_per_key));
    lines.push(format!("supports_speed: {}", lighting.supports_speed));
    lines.push(format!(
        "supported_speeds: {}",
        if lighting.supported_speeds.is_empty() {
            "(not reported)".to_string()
        } else {
            lighting.supported_speeds.join(", ")
        }
    ));
    lines.push(format!(
        "speed: {}",
        lighting.speed.as_deref().unwrap_or("(not reported)")
    ));
    lines.push(format!(
        "supported_directions: {}",
        if lighting.supported_directions.is_empty() {
            "(not reported)".to_string()
        } else {
            lighting.supported_directions.join(", ")
        }
    ));
    lines.push(format!(
        "direction: {}",
        lighting.direction.as_deref().unwrap_or("(not reported)")
    ));
    lines.push(format!(
        "supported_zones: {}",
        if lighting.supported_zones.is_empty() {
            "(not reported)".to_string()
        } else {
            lighting.supported_zones.join(", ")
        }
    ));
    lines.push(format!(
        "rgb_hex: {}",
        lighting.rgb_hex.as_deref().unwrap_or("(not reported)")
    ));
    lines.push(format!(
        "secondary_rgb_hex: {}",
        lighting
            .secondary_rgb_hex
            .as_deref()
            .unwrap_or("(not reported)")
    ));
    lines.push(format!(
        "active_zone: {}",
        lighting.active_zone.as_deref().unwrap_or("(not reported)")
    ));
    lines.push(format!(
        "apply_outcome: {}",
        lighting.apply_outcome.as_deref().unwrap_or("(none)")
    ));
    lines.push(format!("writable: {}", lighting.can_set));
    lines.push(format!("direct_writable: {}", lighting.direct_writable));
    lines.push(format!(
        "privileged_writable: {}",
        lighting.privileged_writable
    ));
    lines.push(format!(
        "authorization_required: {}",
        lighting.authorization_required
    ));
    lines.push(format!("authorization: {}", lighting.authorization));
    lines.push(format!(
        "privileged_helper_installed: {}",
        lighting.privileged_helper_installed
    ));
    lines.push(format!(
        "privileged_helper_reachable: {}",
        lighting.privileged_helper_reachable
    ));
    lines.push(format!(
        "privileged_helper_compatible: {}",
        lighting.privileged_helper_compatible
    ));
    lines.push(format!("polkit_available: {}", lighting.polkit_available));
    lines.push(format!(
        "privileged_lighting_category_available: {}",
        lighting.privileged_lighting_category_available
    ));
    lines.push(format!("write_path_ready: {}", lighting.write_path_ready));
    lines.push(format!(
        "fallback_reason: {}",
        lighting.fallback_reason.as_deref().unwrap_or("(none)")
    ));
    lines.push(format!("status: {}", lighting.status));
    if let Some(error) = &lighting.last_error {
        lines.push(format!("last_error: {error}"));
    }
    lines.join("\n")
}

fn text_or_unknown(value: &str) -> &str {
    if value.is_empty() {
        "(not provided by daemon)"
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(std::path::PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            static NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "rog-helper-issue-report-{}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).expect("temporary test directory");
            Self(path)
        }

        fn file(&self, name: &str) -> gio::File {
            gio::File::for_path(self.0.join(name))
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn tray_navigation_accepts_only_registered_user_pages() {
        let expected = [
            ("dashboard", TrayNavigationTarget::Dashboard),
            ("cpu", TrayNavigationTarget::Cpu),
            ("gpu", TrayNavigationTarget::Gpu),
            ("battery", TrayNavigationTarget::Battery),
            ("ram", TrayNavigationTarget::Memory),
            ("storage", TrayNavigationTarget::Storage),
            ("fans", TrayNavigationTarget::Cooling),
            ("lighting", TrayNavigationTarget::Lighting),
            ("settings", TrayNavigationTarget::Settings),
            ("diagnostics", TrayNavigationTarget::Diagnostics),
        ];

        assert_eq!(TRAY_NAVIGATION_TARGETS, expected.map(|(_, page)| page));
        for (id, page) in expected {
            assert_eq!(TrayNavigationTarget::from_id(id), Some(page));
            assert_eq!(page.id(), id);
        }
        assert_eq!(TrayNavigationTarget::from_id("setup"), None);
        assert_eq!(TrayNavigationTarget::from_id("unknown"), None);
    }

    #[test]
    #[ignore = "requires a GTK display; run explicitly under Xvfb or an active desktop session"]
    fn fan_action_rows_are_nested_in_preferences_group() {
        adw::init().expect("GTK display available");

        let _gpu_state_group = adw::PreferencesGroup::builder()
            .title(GPU_STATE_GROUP_TITLE)
            .build();
        let _lifecycle_group = adw::PreferencesGroup::builder()
            .title(LIFECYCLE_GROUP_TITLE)
            .build();

        let panel = gtk::Box::new(gtk::Orientation::Vertical, 12);
        panel.add_css_class("fan-control-panel");
        let title = gtk::Label::new(Some("Safe Controls"));
        panel.append(&title);
        let mode = gtk::ComboBoxText::new();
        mode.set_sensitive(false);
        let sync = gtk::Switch::new();
        let manual_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 5.0);
        manual_scale.set_sensitive(false);
        let manual_apply = gtk::Button::with_label("Apply");
        manual_apply.set_sensitive(false);
        let manual_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        manual_box.append(&manual_scale);
        manual_box.append(&manual_apply);
        let boost_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        for label in ["5 min", "10 min", "15 min", "Stop"] {
            let button = gtk::Button::with_label(label);
            button.set_sensitive(false);
            boost_box.append(&button);
        }
        let return_auto = gtk::Button::with_label("Return to Auto");
        let copy_diagnostics = gtk::Button::with_label("Copy fan diagnostics");
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.append(&return_auto);
        actions.append(&copy_diagnostics);
        let fan_rows =
            build_fan_action_rows(&panel, &mode, &sync, &manual_box, &boost_box, &actions);
        let titles = [
            "Mode",
            "Sync Fans",
            "Manual Speed",
            "Full Speed Boost",
            "BIOS Default",
        ];

        assert!(panel.is_visible());
        assert!(title.is_visible());
        let mut group = fan_rows.rows[0].parent().expect("row should have a parent");
        while !group.is::<adw::PreferencesGroup>() {
            group = group.parent().expect("row should be inside its group");
        }
        assert!(group.parent().is_some_and(|parent| parent.is::<gtk::Box>()));
        for (row, expected_title) in fan_rows.rows.iter().zip(titles) {
            assert!(row.is_visible());
            assert!(!row.is_activatable());
            assert_eq!(row.title().as_str(), expected_title);
            let mut parent = row.parent();
            let mut ancestors = Vec::new();
            while let Some(widget) = parent {
                ancestors.push(widget.type_().name().to_string());
                parent = widget.parent();
            }
            assert!(
                ancestors.iter().any(|name| name == "AdwPreferencesGroup"),
                "{ancestors:?}"
            );
        }

        assert!(!manual_apply.is_sensitive());
        assert!(!mode.is_sensitive());
        assert!(!manual_scale.is_sensitive());
        assert!(manual_apply.is_visible());
        assert!(mode.is_visible());
        assert!(return_auto.is_visible());
        assert!(copy_diagnostics.is_visible());
        assert_eq!(return_auto.label().as_deref(), Some("Return to Auto"));
        assert_eq!(
            copy_diagnostics.label().as_deref(),
            Some("Copy fan diagnostics")
        );
    }

    #[test]
    #[ignore = "requires a GTK display; run explicitly under Xvfb or an active desktop session"]
    fn saved_profile_editor_retains_new_draft_across_refresh_and_navigation() {
        adw::init().expect("GTK display available");

        let shared = Arc::new(Mutex::new(SharedUiState::default()));
        let syncing = Rc::new(std::cell::Cell::new(false));
        let stack = gtk::Stack::new();
        let editor = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let name = gtk::Entry::new();
        let platform = gtk::ComboBoxText::new();
        platform.append(Some("unchanged"), "Unchanged");
        platform.append(Some("balanced"), "Balanced");
        let charge_enabled = gtk::Switch::new();
        let charge_limit = gtk::SpinButton::with_range(40.0, 100.0, 1.0);
        charge_limit.set_value(80.0);
        editor.append(&name);
        editor.append(&platform);
        editor.append(&charge_enabled);
        editor.append(&charge_limit);
        stack.add_named(&editor, Some("settings"));
        stack.add_named(&gtk::Label::new(Some("Other page")), Some("other"));
        let window = gtk::Window::new();
        window.set_child(Some(&stack));
        window.present();
        while glib::MainContext::default().iteration(false) {}

        let revision = shared.lock().unwrap().render_revision;
        name.set_text("Quiet study 📚");
        platform.set_active_id(Some("balanced"));
        charge_limit.set_value(87.0);
        sync_saved_profile_form(
            &shared,
            &syncing,
            &name,
            &platform,
            &charge_enabled,
            &charge_limit,
            Some(true),
        );
        charge_enabled.set_active(true);
        let creation = {
            let state = shared.lock().unwrap();
            state.saved_profile_creation_draft.clone()
        };
        for _ in 0..3 {
            sync_saved_profile_editor_widgets(
                &syncing,
                &name,
                &platform,
                &charge_enabled,
                &charge_limit,
                None,
                &creation,
            );
        }
        name.grab_focus();
        name.select_region(3, 8);
        while glib::MainContext::default().iteration(false) {}
        let selection = name.selection_bounds();
        let position = name.position();
        stack.set_visible_child_name("other");
        stack.set_visible_child_name("settings");
        sync_saved_profile_editor_widgets(
            &syncing,
            &name,
            &platform,
            &charge_enabled,
            &charge_limit,
            None,
            &creation,
        );
        while glib::MainContext::default().iteration(false) {}

        assert!(
            shared.lock().unwrap().render_revision > revision,
            "new-profile edits must reach shared state when no saved profile is selected"
        );
        assert_eq!(name.text(), "Quiet study 📚");
        assert_eq!(platform.active_id().as_deref(), Some("balanced"));
        assert!(charge_enabled.is_active());
        assert_eq!(charge_limit.value(), 87.0);
        assert_eq!(name.position(), position);
        assert_eq!(name.selection_bounds(), selection);
        drop(window);
    }

    #[test]
    fn tray_navigation_request_is_consumed_once_without_hardware_actions() {
        let mut state = SharedUiState {
            pending_profile: Some("Balanced".to_string()),
            pending_gpu_mode: Some("Hybrid".to_string()),
            ..SharedUiState::default()
        };
        assert!(queue_tray_navigation_request(&mut state, "gpu"));
        assert!(state.show_window);
        assert_eq!(
            take_tray_navigation_request(&mut state),
            Some(TrayNavigationRequest::Page(TrayNavigationTarget::Gpu))
        );
        assert_eq!(take_tray_navigation_request(&mut state), None);
        assert_eq!(state.pending_profile.as_deref(), Some("Balanced"));
        assert_eq!(state.pending_gpu_mode.as_deref(), Some("Hybrid"));
        assert!(!state.quit);

        let mut invalid_state = SharedUiState::default();
        assert!(!queue_tray_navigation_request(
            &mut invalid_state,
            "unknown"
        ));
        assert!(!invalid_state.show_window);
        assert_eq!(take_tray_navigation_request(&mut invalid_state), None);
    }

    #[test]
    fn tray_about_request_remains_separate_from_explicit_quit() {
        let mut state = SharedUiState::default();
        queue_tray_about_request(&mut state);
        assert!(state.show_window);
        assert_eq!(
            take_tray_navigation_request(&mut state),
            Some(TrayNavigationRequest::About)
        );
        assert_eq!(take_tray_navigation_request(&mut state), None);
        assert!(!state.quit);
    }

    #[test]
    fn issue_report_export_uses_exclusive_create_and_preserves_markdown() {
        glib::MainContext::new().block_on(async {
            let directory = TestDirectory::new();
            let report = "# ROG Helper Issue Report\n\nredacted\n";
            let new_file = directory.file("new.md");
            save_collected_issue_report(Some(&new_file), std::future::ready(Ok(report.into())))
                .await
                .expect("new report file");
            assert_eq!(
                std::fs::read(new_file.path().expect("local file path")).unwrap(),
                report.as_bytes()
            );
            #[cfg(unix)]
            assert_eq!(
                std::os::unix::fs::PermissionsExt::mode(
                    &std::fs::metadata(new_file.path().unwrap())
                        .unwrap()
                        .permissions()
                ) & 0o777,
                0o600
            );

            let existing_file = directory.file("existing.md");
            std::fs::write(
                existing_file.path().expect("local file path"),
                b"keep this file",
            )
            .unwrap();
            assert_eq!(
                save_collected_issue_report(
                    Some(&existing_file),
                    std::future::ready(Ok(report.into()))
                )
                .await,
                Err(IssueReportSaveError::Create)
            );
            assert_eq!(
                std::fs::read(existing_file.path().unwrap()).unwrap(),
                b"keep this file"
            );

            let appeared_during_collection = directory.file("appeared.md");
            let appearing_path = appeared_during_collection.path().unwrap();
            assert_eq!(
                save_collected_issue_report(Some(&appeared_during_collection), async move {
                    std::fs::write(&appearing_path, b"created during collection").unwrap();
                    Ok(report.into())
                })
                .await,
                Err(IssueReportSaveError::Create)
            );
            assert_eq!(
                std::fs::read(appeared_during_collection.path().unwrap()).unwrap(),
                b"created during collection"
            );

            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;

                let link_target = directory.0.join("symlink-target.md");
                std::fs::write(&link_target, b"preserve symlink target").unwrap();
                let existing_symlink_path = directory.0.join("existing-symlink.md");
                symlink(&link_target, &existing_symlink_path).unwrap();
                let existing_symlink = gio::File::for_path(&existing_symlink_path);
                assert_eq!(
                    save_collected_issue_report(
                        Some(&existing_symlink),
                        std::future::ready(Ok(report.into()))
                    )
                    .await,
                    Err(IssueReportSaveError::Create)
                );
                assert!(std::fs::symlink_metadata(&existing_symlink_path)
                    .unwrap()
                    .file_type()
                    .is_symlink());
                assert_eq!(
                    std::fs::read(&link_target).unwrap(),
                    b"preserve symlink target"
                );

                let dangling_target = directory.0.join("dangling-target.md");
                let dangling_symlink_path = directory.0.join("dangling-symlink.md");
                symlink(&dangling_target, &dangling_symlink_path).unwrap();
                let dangling_symlink = gio::File::for_path(&dangling_symlink_path);
                assert_eq!(
                    save_collected_issue_report(
                        Some(&dangling_symlink),
                        std::future::ready(Ok(report.into()))
                    )
                    .await,
                    Err(IssueReportSaveError::Create)
                );
                assert!(std::fs::symlink_metadata(&dangling_symlink_path)
                    .unwrap()
                    .file_type()
                    .is_symlink());
                assert!(!dangling_target.exists());
            }

            let cancelled_file = directory.file("cancelled.md");
            assert_eq!(
                save_collected_issue_report(None, std::future::pending::<Result<String, ()>>())
                    .await,
                Err(IssueReportSaveError::Cancelled)
            );
            assert!(!cancelled_file.query_exists(None::<&gio::Cancellable>));

            let failed_collection_file = directory.file("collector-failed.md");
            assert_eq!(
                save_collected_issue_report(
                    Some(&failed_collection_file),
                    std::future::ready(Err(()))
                )
                .await,
                Err(IssueReportSaveError::Collector)
            );
            assert!(!failed_collection_file.query_exists(None::<&gio::Cancellable>));

            let failed_write_file = directory.file("write-failed.md");
            let stream = failed_write_file
                .create_future(gio::FileCreateFlags::PRIVATE, glib::Priority::DEFAULT)
                .await
                .expect("create test stream");
            stream
                .close_future(glib::Priority::DEFAULT)
                .await
                .expect("close test stream");
            assert_eq!(
                write_private_export_stream(stream.upcast_ref(), report.as_bytes()).await,
                Err(PrivateExportFileError::Write)
            );
            assert_eq!(
                std::fs::read(failed_write_file.path().unwrap()).unwrap(),
                b""
            );

            let concurrent_file = directory.file("concurrent.md");
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
            let first_file = concurrent_file.clone();
            let first_barrier = barrier.clone();
            let first = std::thread::spawn(move || {
                first_barrier.wait();
                glib::MainContext::new().block_on(save_collected_issue_report(
                    Some(&first_file),
                    std::future::ready(Ok("# ROG Helper Issue Report\n\nfirst\n".into())),
                ))
            });
            let second_file = concurrent_file.clone();
            let second_barrier = barrier.clone();
            let second = std::thread::spawn(move || {
                second_barrier.wait();
                glib::MainContext::new().block_on(save_collected_issue_report(
                    Some(&second_file),
                    std::future::ready(Ok("# ROG Helper Issue Report\n\nsecond\n".into())),
                ))
            });
            barrier.wait();
            let results = [first.join().unwrap(), second.join().unwrap()];
            assert_eq!(
                results.iter().filter(|result| **result == Ok(())).count(),
                1
            );
            assert_eq!(
                results
                    .iter()
                    .filter(|result| **result == Err(IssueReportSaveError::Create))
                    .count(),
                1
            );
            let saved = std::fs::read(concurrent_file.path().unwrap()).unwrap();
            assert!(saved.ends_with(b"first\n") || saved.ends_with(b"second\n"));
        });
    }

    #[test]
    fn issue_report_export_gate_rejects_reentry_and_recovers_after_errors_and_cancellation() {
        let gate = ExportGate::default();
        let first = gate.start().expect("first export starts");
        assert!(gate.start().is_none());
        drop(first);
        assert!(gate.start().is_some());

        let context = glib::MainContext::new();
        let outcomes: [Result<(), IssueReportSaveError>; 2] = [
            Err(IssueReportSaveError::Collector),
            Err(IssueReportSaveError::Cancelled),
        ];
        for outcome in outcomes {
            let lease = gate.start().expect("export starts after prior lease drops");
            let result = context.block_on(hold_export_lease(lease, std::future::ready(outcome)));
            assert_eq!(result, outcome);
            let lease = gate
                .start()
                .expect("lease recovers after operation returns");
            drop(lease);
        }

        let lease = gate
            .start()
            .expect("export starts before task cancellation");
        let pending = hold_export_lease(lease, std::future::pending::<()>());
        drop(pending);
        assert!(gate.start().is_some());
    }

    #[test]
    fn issue_report_partial_write_error_is_reported() {
        let error = glib::Error::new(gio::IOErrorEnum::Failed, "injected partial write");
        assert_eq!(
            classify_private_export_write(Ok((b"partial".to_vec(), 7, Some(error)))),
            Err(PrivateExportFileError::Write)
        );
    }

    #[test]
    fn settings_backup_writes_the_supplied_persisted_configuration_and_preserves_future_fields() {
        glib::MainContext::new().block_on(async {
            let directory = TestDirectory::new();
            let destination = directory.file("rog-helper-settings-backup.toml");
            let mut persisted = AppConfig::default();
            persisted.ui.close_behavior = CloseBehavior::ExitApplication;
            persisted.dashboard.compact = true;
            persisted.controls.preferred_charge_limit = Some(85);
            persisted.controls.preferred_profile_id = Some("quiet".into());
            persisted.automation.enabled = true;
            persisted.automation.ac_profile_id = Some("quiet".into());
            persisted.automation.battery_threshold_percent = Some(20);
            persisted.automation.manual_override = true;
            persisted.future_fields.insert(
                "future_api_token".into(),
                toml::Value::String("unknown fields are included as stored".into()),
            );
            let mut profile = NamedProfile::empty("quiet", "Quiet profile");
            profile
                .future_fields
                .insert("future_profile_value".into(), toml::Value::Integer(9));
            persisted.profiles.push(profile);
            let before_export = persisted.clone();
            let mut widget_draft = persisted.clone();
            widget_draft.dashboard.compact = false;
            widget_draft.ui.close_behavior = CloseBehavior::MinimizeToTray;
            let config_path = directory.0.join("config.toml");
            let persisted_bytes = config_to_toml(&persisted).unwrap();
            std::fs::write(&config_path, &persisted_bytes).unwrap();

            let saved_config = read_persisted_config(&config_path).expect("persisted config");
            save_settings_backup(Some(&destination), &saved_config)
                .await
                .expect("private settings backup");

            let path = destination.path().expect("local temporary path");
            let contents = std::fs::read_to_string(&path).unwrap();
            let round_trip: AppConfig = toml::from_str(&contents).expect("valid backup TOML");
            assert_eq!(round_trip, persisted);
            assert_eq!(persisted, before_export);
            assert_eq!(
                std::fs::read(&config_path).unwrap(),
                persisted_bytes.as_bytes()
            );
            assert_ne!(round_trip.dashboard.compact, widget_draft.dashboard.compact);
            assert!(contents.contains("future_api_token"));
            assert!(contents.contains("future_profile_value"));
            #[cfg(unix)]
            assert_eq!(
                std::os::unix::fs::PermissionsExt::mode(
                    &std::fs::metadata(path).unwrap().permissions()
                ) & 0o777,
                0o600
            );
        });
    }

    #[test]
    fn settings_backup_reads_valid_persisted_schema_and_rejects_malformed_files() {
        let directory = TestDirectory::new();
        let old_config = directory.0.join("old-config.toml");
        std::fs::write(
            &old_config,
            "version = 2\nfuture_root = 'retain me'\n[ui]\nlaunch_on_login = true\nfuture_ui = 'retain too'\n",
        )
        .unwrap();
        let loaded = read_persisted_config(&old_config).expect("supported older schema");
        assert!(loaded.ui.launch_on_login);
        assert_eq!(
            loaded.future_fields["future_root"],
            toml::Value::String("retain me".into())
        );
        assert_eq!(
            loaded.ui.future_fields["future_ui"],
            toml::Value::String("retain too".into())
        );

        let malformed = directory.0.join("malformed.toml");
        std::fs::write(&malformed, "version = [not a version\n").unwrap();
        assert!(read_persisted_config(&malformed).is_err());
        assert!(read_persisted_config(&directory.0.join("missing.toml")).is_err());
    }

    #[test]
    fn settings_backup_never_replaces_existing_or_concurrently_created_destinations() {
        glib::MainContext::new().block_on(async {
            let directory = TestDirectory::new();
            let existing = directory.file("existing.toml");
            std::fs::write(existing.path().unwrap(), b"keep existing bytes").unwrap();
            assert!(matches!(
                save_settings_backup(Some(&existing), &AppConfig::default()).await,
                Err(SettingsBackupError::Create)
            ));
            assert_eq!(
                std::fs::read(existing.path().unwrap()).unwrap(),
                b"keep existing bytes"
            );

            let concurrent_file = directory.file("concurrent.toml");
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
            let first_file = concurrent_file.clone();
            let first_barrier = barrier.clone();
            let first = std::thread::spawn(move || {
                first_barrier.wait();
                glib::MainContext::new().block_on(save_settings_backup(
                    Some(&first_file),
                    &AppConfig::default(),
                ))
            });
            let second_file = concurrent_file.clone();
            let second_barrier = barrier.clone();
            let second = std::thread::spawn(move || {
                second_barrier.wait();
                glib::MainContext::new().block_on(save_settings_backup(
                    Some(&second_file),
                    &AppConfig::default(),
                ))
            });
            barrier.wait();
            let results = [first.join().unwrap(), second.join().unwrap()];
            assert_eq!(
                results.iter().filter(|result| **result == Ok(())).count(),
                1
            );
            assert_eq!(
                results
                    .iter()
                    .filter(|result| **result == Err(SettingsBackupError::Create))
                    .count(),
                1
            );
            toml::from_str::<AppConfig>(
                &std::fs::read_to_string(concurrent_file.path().unwrap()).unwrap(),
            )
            .expect("the winning export is complete TOML");

            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;

                let target_path = directory.0.join("target.toml");
                std::fs::write(&target_path, b"preserve symlink target").unwrap();
                let link_path = directory.0.join("existing-link.toml");
                symlink(&target_path, &link_path).unwrap();
                let link = gio::File::for_path(&link_path);
                assert!(matches!(
                    save_settings_backup(Some(&link), &AppConfig::default()).await,
                    Err(SettingsBackupError::Create)
                ));
                assert!(std::fs::symlink_metadata(&link_path)
                    .unwrap()
                    .file_type()
                    .is_symlink());
                assert_eq!(
                    std::fs::read(&target_path).unwrap(),
                    b"preserve symlink target"
                );

                let dangling_path = directory.0.join("dangling-link.toml");
                let dangling_target = directory.0.join("missing-target.toml");
                symlink(&dangling_target, &dangling_path).unwrap();
                let dangling = gio::File::for_path(&dangling_path);
                assert!(matches!(
                    save_settings_backup(Some(&dangling), &AppConfig::default()).await,
                    Err(SettingsBackupError::Create)
                ));
                assert!(std::fs::symlink_metadata(&dangling_path)
                    .unwrap()
                    .file_type()
                    .is_symlink());
                assert!(!dangling_target.exists());
            }
        });
    }

    #[test]
    fn settings_backup_cancellation_configuration_and_serialization_failures_create_nothing() {
        glib::MainContext::new().block_on(async {
            let directory = TestDirectory::new();
            let config = AppConfig::default();
            assert_eq!(
                save_settings_backup(None, &config).await,
                Err(SettingsBackupError::Cancelled)
            );

            let config_failure = directory.file("config-failure.toml");
            assert!(read_persisted_config(&directory.0.join("missing-config.toml")).is_err());
            assert!(!config_failure.query_exists(None::<&gio::Cancellable>));

            let invalid_file = directory.file("invalid.toml");
            let mut invalid = AppConfig::default();
            invalid.controls.preferred_charge_limit = Some(39);
            assert!(matches!(
                save_settings_backup(Some(&invalid_file), &invalid).await,
                Err(SettingsBackupError::Serialization(_))
            ));
            assert!(!invalid_file.query_exists(None::<&gio::Cancellable>));
        });
    }

    #[test]
    fn settings_backup_export_gate_rejects_reentry_and_recovers_after_cancellation() {
        let gate = ExportGate::default();
        let first = gate.start().expect("first backup starts");
        assert!(gate.start().is_none());
        drop(first);
        let second = gate.start().expect("backup can start after cancellation");
        drop(second);
        assert!(gate.start().is_some());
    }

    #[test]
    fn settings_backup_copy_discloses_preserved_future_fields_and_inert_export() {
        assert!(SETTINGS_BACKUP_DESCRIPTION.contains("automation rules"));
        assert!(SETTINGS_BACKUP_DESCRIPTION.contains("fan/lighting settings"));
        assert!(SETTINGS_BACKUP_DESCRIPTION
            .contains("future fields are included as stored and may contain sensitive data"));
        assert!(SETTINGS_BACKUP_DESCRIPTION.contains("inspect the file before sharing"));
        assert!(SETTINGS_BACKUP_DESCRIPTION.contains("Exporting does not apply settings"));
        assert!(SETTINGS_BACKUP_DESCRIPTION.contains("Restore is not supported"));
    }

    #[test]
    fn settings_backup_partial_write_error_leaves_incomplete_new_file_visible() {
        glib::MainContext::new().block_on(async {
            let directory = TestDirectory::new();
            let file = directory.file("incomplete.toml");
            let stream = file
                .create_future(gio::FileCreateFlags::PRIVATE, glib::Priority::DEFAULT)
                .await
                .expect("exclusive private file");
            stream
                .write_all_future(b"partial".to_vec(), glib::Priority::DEFAULT)
                .await
                .expect("write partial fixture");
            stream
                .close_future(glib::Priority::DEFAULT)
                .await
                .expect("close fixture");
            assert_eq!(
                write_private_export_stream(stream.upcast_ref(), b"remainder").await,
                Err(PrivateExportFileError::Write)
            );
            assert_eq!(std::fs::read(file.path().unwrap()).unwrap(), b"partial");

            let error = glib::Error::new(gio::IOErrorEnum::Failed, "injected partial write");
            assert_eq!(
                classify_private_export_write(Ok((b"partial".to_vec(), 7, Some(error)))),
                Err(PrivateExportFileError::Write)
            );
        });
    }

    #[test]
    fn issue_report_collector_timeout_stops_and_reaps_subprocess() {
        glib::MainContext::new().block_on(async {
            let sleep = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .map(|path| path.join("sleep"))
                .find(|path| path.is_file())
                .expect("POSIX sleep is available in the test environment");
            let command = gio::Subprocess::newv(
                &[sleep.as_os_str(), std::ffi::OsStr::new("30")],
                gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
            )
            .expect("start timeout fixture");
            assert_eq!(
                collect_issue_report(&command, Duration::from_millis(50)).await,
                Err(IssueReportSaveError::CollectorTimeout)
            );
            assert!(command.has_exited() || command.has_signaled());
        });
    }

    #[test]
    fn cooling_layout_breakpoints_keep_controls_readable() {
        assert_eq!(fan_layout(719), FanLayout::Narrow);
        assert_eq!(fan_layout(720), FanLayout::Medium);
        assert_eq!(fan_layout(1119), FanLayout::Medium);
        assert_eq!(fan_layout(1120), FanLayout::Wide);
    }

    #[test]
    fn desktop_identity_uses_effective_uid_and_rejects_missing_identity() {
        assert_eq!(
            effective_uid_from_status("Uid:\t1000\t0\t0\t0\n").unwrap(),
            0
        );
        assert_eq!(
            effective_uid_from_status("Uid:\t0\t1000\t1000\t1000\n").unwrap(),
            1000
        );
        assert!(effective_uid_from_status("Uid: broken").is_err());
        assert!(effective_uid_from_status("").is_err());
    }

    #[test]
    fn setup_access_labels_fan_telemetry_without_calling_it_a_failure() {
        assert_eq!(
            setup_permission_label(PermissionKind::FanControls, PermissionState::ReadOnly),
            "Telemetry only"
        );
        assert_eq!(
            setup_permission_label(
                PermissionKind::CpuPolicyWrites,
                PermissionState::AuthorizationRequired
            ),
            "Authentication on Apply"
        );
        assert_eq!(
            setup_dependency_label(DependencyKind::Supergfxd, DependencyState::NotAvailable),
            "Missing optional backend"
        );
    }

    fn ov<T>(value: T) -> OwnedValue
    where
        T: Into<Value<'static>>,
    {
        OwnedValue::try_from(value.into()).expect("OwnedValue conversion should succeed")
    }

    #[test]
    fn old_daemon_automation_status_decodes_with_safe_optional_defaults() {
        let old_status = HashMap::from([
            (
                dbus_keys::state::AUTOMATION_STATE.to_string(),
                ov("monitoring".to_string()),
            ),
            (
                dbus_keys::state::AUTOMATION_EXPLANATION.to_string(),
                ov("legacy status".to_string()),
            ),
        ]);
        let decoded = automation_status_from_dbus(&old_status);
        assert_eq!(decoded.state, "monitoring");
        assert_eq!(decoded.explanation, "legacy status");
        assert_eq!(decoded.source_freshness, "unknown");
        assert_eq!(decoded.retry_status, "not scheduled");
        assert!(decoded.pending_profile_id.is_none());
        assert!(decoded.component_results.is_empty());
    }

    #[test]
    fn structured_component_status_decodes_when_legacy_summary_is_absent() {
        let component = HashMap::from([
            ("state".to_string(), ov("failed".to_string())),
            ("detail".to_string(), ov("readback mismatch".to_string())),
        ]);
        let status = HashMap::from([(
            dbus_keys::state::AUTOMATION_COMPONENT_BATTERY_LIMIT.to_string(),
            ov(component),
        )]);
        let decoded = automation_status_from_dbus(&status);
        assert_eq!(decoded.component_results.len(), 1);
        assert!(decoded.component_results[0].contains("battery_charge_limit: failed"));
        assert!(decoded.component_results[0].contains("readback mismatch"));
    }

    #[test]
    fn automation_resume_is_available_for_paused_or_blocked_states() {
        assert!(automation_can_resume("manual_override"));
        assert!(automation_can_resume("blocked"));
        assert!(automation_can_resume("error"));
        assert!(automation_can_resume("failed"));
        assert!(!automation_can_resume("monitoring"));
        assert!(!automation_can_resume("disabled"));
    }

    #[test]
    fn fan_curve_ui_accepts_only_safe_eight_point_drafts_and_presets() {
        for preset in ["quiet", "balanced", "performance"] {
            assert!(validate_ui_fan_curve(&fan_curve_preset(preset)).is_ok());
        }
        let mut invalid = fan_curve_preset("balanced");
        invalid.pop();
        assert!(validate_ui_fan_curve(&invalid).is_err());
        let mut invalid = fan_curve_preset("balanced");
        invalid[1].0 = invalid[0].0;
        assert!(validate_ui_fan_curve(&invalid).is_err());
        let mut invalid = fan_curve_preset("balanced");
        invalid[5].1 = 50;
        assert!(validate_ui_fan_curve(&invalid).is_err());
    }

    #[test]
    fn curve_apply_requires_writable_dirty_and_valid_draft() {
        assert!(!fan_curve_apply_enabled(false, true, true));
        assert!(!fan_curve_apply_enabled(true, false, true));
        assert!(!fan_curve_apply_enabled(true, true, false));
        assert!(fan_curve_apply_enabled(true, true, true));
    }

    #[test]
    fn guardian_status_keeps_unknown_and_unverified_states_explicit() {
        let mut state = FanState::from_fans(Vec::new());
        state.guardian_status = Some(rog_core::FanGuardianStatus {
            available: true,
            state: "driver_reported_auto".to_string(),
            recovery_armed: false,
            recovery_attempts: 0,
            last_recovery_result: "driver_reported_auto".to_string(),
        });
        let summary = fan_guardian_summary(&state, None);
        assert!(summary.contains("Driver reported Auto"));
        assert!(summary.contains("Physical validation: Required"));
        assert!(summary.contains("firmware response unverified"));
        assert!(!summary.contains("safe"));
        state.guardian_status = None;
        assert!(fan_guardian_summary(&state, None).contains("Current mode: unknown"));
    }

    #[test]
    fn auto_gui_action_is_limited_to_armed_marker_recovery() {
        let fans = ["asus-wmi:cpu", "asus-wmi:gpu", "asus-wmi:mid"]
            .into_iter()
            .enumerate()
            .map(|(index, id)| {
                let mut fan = FanInfo::read_only_from_telemetry(
                    index as u32 + 1,
                    &rog_core::FanTelemetry {
                        stable_id: id.to_string(),
                        hwmon_device: "fixture".to_string(),
                        hwmon_path: "/fixture".to_string(),
                        input_path: "/fixture/fan_input".to_string(),
                        raw_label: Some(id.to_string()),
                        display_label: id.to_string(),
                        rpm: Some(2000),
                        source: "fixture".to_string(),
                        sampled_at_ms: 1,
                        freshness: "fresh".to_string(),
                        telemetry_available: true,
                        telemetry_reason: "fixture".to_string(),
                    },
                );
                fan.backend = "asus-wmi-curve".to_string();
                fan.mapping_confidence = FanMappingConfidence::HardwareLabel;
                fan.pwm_endpoint_verified = true;
                fan.supports_auto = true;
                fan.fan_write_policy.recovery_available = true;
                fan.curve_readback = Some(rog_core::FanCurveReadback {
                    curve: rog_core::FanCurve {
                        domain: rog_core::FanDomain::Cpu,
                        points: Vec::new(),
                    },
                    raw_pwm: Vec::new(),
                    enable_mode: 2,
                });
                fan
            })
            .collect::<Vec<_>>();
        let guardian = rog_core::FanGuardianStatus {
            available: true,
            state: "unarmed".to_string(),
            recovery_armed: false,
            recovery_attempts: 0,
            last_recovery_result: "not_run".to_string(),
        };
        assert!(!fan_auto_action_available(
            &fans,
            Some("asus-wmi:cpu"),
            Some(&guardian)
        ));
        let armed = rog_core::FanGuardianStatus {
            state: "recovery_required".to_string(),
            recovery_armed: true,
            ..guardian.clone()
        };
        assert!(fan_auto_action_available(
            &fans,
            Some("asus-wmi:cpu"),
            Some(&armed)
        ));
        assert!(!fan_auto_action_available(
            &fans,
            Some("unknown"),
            Some(&armed)
        ));
        let conflicting = rog_core::FanGuardianStatus {
            state: "unarmed".to_string(),
            ..armed.clone()
        };
        assert!(!fan_auto_action_available(
            &fans,
            Some("asus-wmi:cpu"),
            Some(&conflicting)
        ));
        assert!(!fan_auto_action_available(
            &fans,
            Some("asus-wmi:cpu"),
            None
        ));
        let state = FanState {
            fans: fans.clone(),
            guardian_status: Some(guardian),
            ..FanState::from_fans(Vec::new())
        };
        assert!(fan_auto_status_text(&state).contains("Firmware state is unverified"));
        let mut boost = FanState {
            fans,
            guardian_status: Some(armed),
            mode: FanControlMode::FullSpeedBoost,
            ..FanState::from_fans(Vec::new())
        };
        assert!(fan_boost_recovery_available(&boost));
        boost.guardian_status = None;
        assert!(!fan_boost_recovery_available(&boost));
        boost.guardian_status = Some(rog_core::FanGuardianStatus {
            available: true,
            state: "unarmed".to_string(),
            recovery_armed: false,
            recovery_attempts: 0,
            last_recovery_result: "not_run".to_string(),
        });
        assert!(!fan_boost_recovery_available(&boost));
    }

    #[test]
    fn recognised_asus_channels_precede_unverified_rpm_endpoints() {
        let mut ids = [
            "PNP0C0B:00:fan1",
            "asus-wmi:mid",
            "asus-wmi:gpu",
            "asus-wmi:cpu",
        ];
        ids.sort_by_key(|id| fan_display_priority(id));
        assert_eq!(
            ids,
            [
                "asus-wmi:cpu",
                "asus-wmi:gpu",
                "asus-wmi:mid",
                "PNP0C0B:00:fan1"
            ]
        );
        assert_eq!(
            fan_mapping_status(3, false),
            "ASUS channel mappings: 3/3 verified"
        );
        assert_eq!(
            fan_mapping_status(3, true),
            "Additional sensor identity unverified"
        );
    }

    #[test]
    fn curve_draft_returns_to_clean_when_it_matches_backend_baseline() {
        let baseline = fan_curve_preset("balanced");
        assert!(!fan_curve_draft_is_dirty(&baseline, Some(&baseline)));
        let changed = fan_curve_preset("quiet");
        assert!(fan_curve_draft_is_dirty(&changed, Some(&baseline)));
        assert!(fan_curve_draft_is_dirty(&changed, None));
    }

    #[test]
    fn fan_curve_access_labels_distinguish_capability_and_permission_states() {
        let telemetry = FanTelemetry {
            stable_id: "fixture:fan1".to_string(),
            hwmon_device: "asus".to_string(),
            hwmon_path: "/sys/class/hwmon/hwmon0".to_string(),
            input_path: "/sys/class/hwmon/hwmon0/fan1_input".to_string(),
            raw_label: Some("cpu_fan".to_string()),
            display_label: "CPU".to_string(),
            rpm: Some(2400),
            source: "/sys/class/hwmon/hwmon0/fan1_input".to_string(),
            sampled_at_ms: 1,
            freshness: "fresh".to_string(),
            telemetry_available: true,
            telemetry_reason: "fresh_numeric".to_string(),
        };
        let mut fan = FanInfo::read_only_from_telemetry(0, &telemetry);
        fan.supports_curve = true;
        fan.supports_auto = true;
        fan.id = "asus-wmi:cpu".to_string();
        fan.fan_write_policy = FanWritePolicyDecision {
            state: FanWriteSupportState::VerifiedWrite,
            reason: "test_fixture".to_string(),
            explanation: "test-only verified policy".to_string(),
            abi_detected: true,
            curve_readable: true,
            backend_writable: true,
            physical_validation_recorded: true,
            custom_curve_authorized: true,
            recovery_available: true,
            ..FanWritePolicyDecision::default()
        };
        assert!(fan_curve_tab_available(
            std::slice::from_ref(&fan),
            "asus-wmi:cpu"
        ));
        assert!(profile_fan_role_available(
            std::slice::from_ref(&fan),
            rog_core::ProfileFanRole::Cpu,
            true
        ));
        assert!(profile_fan_role_available(
            std::slice::from_ref(&fan),
            rog_core::ProfileFanRole::Cpu,
            false
        ));
        assert!(!fan_curve_tab_available(
            std::slice::from_ref(&fan),
            "asus-wmi:gpu"
        ));
        assert!(!fan_curve_tab_available(
            std::slice::from_ref(&fan),
            "hwmon-fan-1"
        ));
        fan.curve_readback = Some(FanCurveReadback {
            curve: FanCurve {
                domain: FanDomain::Cpu,
                points: fan_curve_preset("balanced")
                    .into_iter()
                    .map(|(temp_c, duty_percent)| FanPoint {
                        temp_c,
                        duty_percent,
                    })
                    .collect(),
            },
            raw_pwm: vec![40; 8],
            enable_mode: 2,
        });
        for (state, expected) in [
            ("direct", "Direct curve control"),
            ("authorization_required", "Authorization required"),
            ("authorization_denied", "Authorization denied"),
            ("helper_missing", "Privileged helper missing"),
            ("unsafe_read_only", "Unsafe or unverified mapping"),
            ("telemetry_only", "Telemetry only"),
        ] {
            fan.access_state = state.to_string();
            fan.controllable = state == "direct";
            assert!(fan_curve_access_label(Some(&fan)).contains(expected));
        }
        fan.fan_write_policy.state = FanWriteSupportState::Unverified;
        fan.fan_write_policy.custom_curve_authorized = false;
        fan.fan_write_policy.physical_validation_recorded = false;
        fan.fan_write_policy.explanation = "no approved physical validation record".to_string();
        assert!(fan_curve_access_label(Some(&fan)).contains("Unverified"));
        assert!(fan_curve_access_label(None).contains("Unsupported"));
    }

    #[test]
    fn unverified_fan_is_not_reported_as_a_missing_helper() {
        let telemetry = FanTelemetry {
            stable_id: "asus-wmi:cpu".to_string(),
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
        fan.pwm_endpoint_verified = true;
        fan.fan_write_policy.abi_detected = true;
        fan.fan_write_policy.state = FanWriteSupportState::Unverified;
        fan.fan_write_policy.reason = "no_exact_validation_record".to_string();
        let state = FanState::from_fans(vec![fan]);
        let helper = PrivilegedStatus::unavailable(true, true);

        assert_eq!(
            fan_privileged_access_state(Some(&helper), &state),
            AccessUiState::PhysicalValidationRequired
        );

        let helper = PrivilegedStatus {
            system_bus_connected: true,
            privileged_helper_installed: true,
            privileged_helper_reachable: true,
            privileged_helper_compatible: true,
            privileged_helper_version: Some("0.5.0".to_string()),
            polkit_available: true,
            authorization_backend: "polkit".to_string(),
            authorization_state: AuthorizationState::NotChecked,
            privileged_categories_available: vec![],
        };
        let mut readable_fan = state.fans[0].clone();
        readable_fan.fan_write_policy.abi_detected = false;
        readable_fan.fan_write_policy.reason.clear();
        readable_fan.controllable = true;
        assert_eq!(
            fan_privileged_access_state(Some(&helper), &FanState::from_fans(vec![readable_fan])),
            AccessUiState::BackendMissing
        );
    }

    #[test]
    fn unverified_curve_keeps_local_drafting_and_recovery_without_apply() {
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
        fan.supports_auto = true;
        fan.fan_write_policy = FanWritePolicyDecision {
            state: FanWriteSupportState::Unverified,
            reason: "no_matching_record".to_string(),
            explanation: "physical fan-write support is unverified".to_string(),
            abi_detected: true,
            curve_readable: true,
            backend_writable: true,
            physical_validation_recorded: false,
            custom_curve_authorized: false,
            recovery_available: true,
            ..FanWritePolicyDecision::default()
        };
        fan.curve_readback = Some(FanCurveReadback {
            curve: FanCurve {
                domain: FanDomain::Cpu,
                points: fan_curve_preset("balanced")
                    .into_iter()
                    .map(|(temp_c, duty_percent)| FanPoint {
                        temp_c,
                        duty_percent,
                    })
                    .collect(),
            },
            raw_pwm: vec![40; 8],
            enable_mode: 2,
        });

        assert!(fan_curve_import_available(&fan));
        assert!(fan_curve_tab_available(std::slice::from_ref(&fan), &fan.id));
        assert!(fan_curve_draft_editable(&fan));
        assert!(!fan_curve_apply_authorized(&fan));
        assert!(!fan_curve_apply_enabled(
            fan_curve_apply_authorized(&fan),
            true,
            true
        ));
        assert!(fan_auto_recovery_available(&fan));
    }

    #[test]
    fn fan_write_policy_dbus_decoder_preserves_fail_closed_decision() {
        use dbus_keys::fan_caps as keys;
        let map = HashMap::from([
            (
                keys::WRITE_SUPPORT_STATE.to_string(),
                ov("unverified".to_string()),
            ),
            (
                keys::WRITE_SUPPORT_REASON.to_string(),
                ov("no_matching_record".to_string()),
            ),
            (
                keys::WRITE_SUPPORT_EXPLANATION.to_string(),
                ov("no approved physical validation record".to_string()),
            ),
            (keys::CURVE_ABI_DETECTED.to_string(), OwnedValue::from(true)),
            (keys::FAN_CURVE_READABLE.to_string(), OwnedValue::from(true)),
            (keys::BACKEND_WRITABLE.to_string(), OwnedValue::from(true)),
            (
                keys::PHYSICAL_VALIDATION_RECORDED.to_string(),
                OwnedValue::from(false),
            ),
            (
                keys::CUSTOM_CURVE_AUTHORIZED.to_string(),
                OwnedValue::from(false),
            ),
            (keys::RECOVERY_AVAILABLE.to_string(), OwnedValue::from(true)),
            (
                keys::SENSOR_MINIMUM_TEMPERATURE_C.to_string(),
                OwnedValue::from(5_u64),
            ),
            (
                keys::HIGH_TEMPERATURE_C.to_string(),
                OwnedValue::from(85_u64),
            ),
            (
                keys::HIGH_TEMPERATURE_MINIMUM_DUTY_PERCENT.to_string(),
                OwnedValue::from(70_u64),
            ),
            (
                keys::TERMINAL_TEMPERATURE_C.to_string(),
                OwnedValue::from(95_u64),
            ),
            (
                keys::TERMINAL_DUTY_PERCENT.to_string(),
                OwnedValue::from(100_u64),
            ),
        ]);

        let policy = fan_write_policy_from_dbus(&map);
        assert_eq!(policy.state, FanWriteSupportState::Unverified);
        assert!(policy.abi_detected);
        assert!(policy.curve_readable);
        assert!(policy.backend_writable);
        assert!(!policy.physical_validation_recorded);
        assert!(!policy.custom_curve_authorized);
        assert!(policy.recovery_available);
        assert_eq!(policy.high_temperature_c, Some(85));
        assert_eq!(policy.sensor_minimum_temperature_c, Some(5));
        assert_eq!(policy.high_temperature_minimum_duty_percent, Some(70));
        assert_eq!(policy.terminal_duty_percent, Some(100));
    }

    #[test]
    fn fan_card_status_uses_operation_access_not_generic_controllable_flag() {
        let telemetry = FanTelemetry {
            stable_id: "fixture:fan1".to_string(),
            hwmon_device: "asus".to_string(),
            hwmon_path: "/sys/class/hwmon/hwmon8".to_string(),
            input_path: "/sys/class/hwmon/hwmon8/fan1_input".to_string(),
            raw_label: Some("cpu_fan".to_string()),
            display_label: "CPU Fan".to_string(),
            rpm: Some(0),
            source: "/sys/class/hwmon/hwmon8/fan1_input".to_string(),
            sampled_at_ms: 1,
            freshness: "fresh".to_string(),
            telemetry_available: true,
            telemetry_reason: "fresh_numeric".to_string(),
        };
        let mut fan = FanInfo::read_only_from_telemetry(0, &telemetry);
        fan.mapping_confidence = FanMappingConfidence::HardwareLabel;
        fan.pwm_endpoint_verified = true;
        fan.controllable = true;
        fan.access_state = "authorization_denied".to_string();

        assert_eq!(fan_status_text(&fan), "Authorization denied");
        assert!(!fan_access_is_authorized(&fan));
    }

    #[test]
    fn fan_diagnostics_calls_numeric_zero_readable_not_spinning() {
        let sampled_at_ms = now_ms();
        let mut telemetry = TelemetrySnapshot::empty_now(sampled_at_ms);
        telemetry.fan_rows.push(FanTelemetry {
            stable_id: "fixture:fan1".to_string(),
            hwmon_device: "asus".to_string(),
            hwmon_path: "/sys/class/hwmon/hwmon8".to_string(),
            input_path: "/sys/class/hwmon/hwmon8/fan1_input".to_string(),
            raw_label: Some("cpu_fan".to_string()),
            display_label: "CPU Fan".to_string(),
            rpm: Some(0),
            source: "/sys/class/hwmon/hwmon8/fan1_input".to_string(),
            sampled_at_ms,
            freshness: "fresh".to_string(),
            telemetry_available: true,
            telemetry_reason: "fresh_numeric".to_string(),
        });

        let report = fan_diagnostics_text(&telemetry);

        assert!(report.contains("readable_numeric_fan_inputs: 1"));
        assert!(report.contains("nonzero_fan_inputs: 0"));
        assert!(!report.contains("fan_inputs_reporting_rpm"));
    }

    #[test]
    fn fan_rpm_text_displays_only_fresh_numeric_samples() {
        let sampled_at_ms = 10_000;
        let telemetry = FanTelemetry {
            stable_id: "fixture:fan1".to_string(),
            hwmon_device: "asus".to_string(),
            hwmon_path: "fixture".to_string(),
            input_path: "fixture/fan1_input".to_string(),
            raw_label: Some("cpu_fan".to_string()),
            display_label: "CPU Fan".to_string(),
            rpm: Some(0),
            source: "fixture/fan1_input".to_string(),
            sampled_at_ms,
            freshness: "fresh".to_string(),
            telemetry_available: true,
            telemetry_reason: "fresh_numeric".to_string(),
        };
        let mut fan = FanInfo::read_only_from_telemetry(0, &telemetry);

        assert_eq!(fan_rpm_text(&fan, sampled_at_ms), "0 RPM");
        fan.current_rpm = Some(2400);
        assert_eq!(fan_rpm_text(&fan, sampled_at_ms + 1), "2400 RPM");
        assert_eq!(
            fan_rpm_text(&fan, sampled_at_ms + FAN_SAMPLE_MAX_AGE_MS + 1),
            "Unknown RPM"
        );
        fan.telemetry_reason = "malformed_numeric".to_string();
        fan.rpm_readable = false;
        assert_eq!(fan_rpm_text(&fan, sampled_at_ms), "Unknown RPM");
    }

    #[test]
    fn curve_readback_mapping_requires_exactly_eight_points_and_raw_values() {
        let readback = FanCurveReadback {
            curve: FanCurve {
                domain: FanDomain::Cpu,
                points: fan_curve_preset("balanced")
                    .into_iter()
                    .map(|(temp_c, duty_percent)| FanPoint {
                        temp_c,
                        duty_percent,
                    })
                    .collect(),
            },
            raw_pwm: vec![40; 8],
            enable_mode: 2,
        };
        assert_eq!(
            fan_curve_points_from_readback(&readback),
            Some(fan_curve_preset("balanced"))
        );
        let mut incomplete = readback;
        incomplete.raw_pwm.pop();
        assert_eq!(fan_curve_points_from_readback(&incomplete), None);
    }

    #[test]
    fn lighting_status_separates_cancel_denial_and_backend_disappearance() {
        assert!(friendly_lighting_error("authorization cancelled").contains("cancelled"));
        assert!(friendly_lighting_error("authorization denied").contains("denied"));
        assert!(friendly_lighting_error("Aura device disappeared").contains("disappeared"));
    }

    #[test]
    fn privileged_status_decoder_preserves_access_infrastructure_state() {
        let mut map = HashMap::new();
        map.insert(
            dbus_keys::privileged_status::SYSTEM_BUS_CONNECTED.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::privileged_status::HELPER_INSTALLED.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::privileged_status::HELPER_REACHABLE.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::privileged_status::HELPER_COMPATIBLE.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::privileged_status::POLKIT_AVAILABLE.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::privileged_status::AUTHORIZATION_STATE.to_string(),
            ov("denied".to_string()),
        );
        map.insert(
            dbus_keys::privileged_status::CATEGORIES_AVAILABLE.to_string(),
            ov(vec!["cpu".to_string(), "fans".to_string()]),
        );

        let status = privileged_status_from_dbus(&map);
        assert!(status.system_bus_connected);
        assert!(status.privileged_helper_installed);
        assert!(status.privileged_helper_reachable);
        assert!(status.privileged_helper_compatible);
        assert!(status.polkit_available);
        assert_eq!(status.authorization_state, AuthorizationState::Denied);
        assert_eq!(
            status.privileged_categories_available,
            [PrivilegedCategory::Cpu, PrivilegedCategory::Fans]
        );
    }

    #[test]
    fn daemon_identity_requires_matching_api_and_package_version() {
        let mut map = HashMap::new();
        map.insert(
            dbus_keys::daemon_info::API_VERSION.to_string(),
            OwnedValue::from(u64::from(dbus_keys::DAEMON_API_VERSION)),
        );
        map.insert(
            dbus_keys::daemon_info::PACKAGE_VERSION.to_string(),
            ov("0.3.0".to_string()),
        );
        map.insert(
            dbus_keys::daemon_info::BUILD_ID.to_string(),
            ov("build-a".to_string()),
        );

        let matching = daemon_identity_from_dbus(&map, "0.3.0", "build-a");
        assert!(matching.connected);
        assert!(matching.compatible);
        assert!(!matching.is_stale());

        let stale = daemon_identity_from_dbus(&map, "0.4.0", "build-a");
        assert!(stale.connected);
        assert!(!stale.compatible);
        assert!(stale.is_stale());
        assert!(stale.detail.contains("Restart") || stale.detail.contains("running session"));

        let stale_same_public_version = daemon_identity_from_dbus(&map, "0.3.0", "build-b");
        assert!(!stale_same_public_version.compatible);
        assert!(stale_same_public_version.is_stale());

        map.remove(dbus_keys::daemon_info::BUILD_ID);
        let legacy_identity = daemon_identity_from_dbus(&map, "0.3.0", "build-a");
        assert!(!legacy_identity.compatible);
        assert!(legacy_identity.is_stale());
    }

    #[test]
    fn daemon_identity_treats_missing_wrongly_typed_and_future_fields_as_incompatible() {
        let mut map = HashMap::from([(
            dbus_keys::daemon_info::PACKAGE_VERSION.to_string(),
            ov("0.4.0".to_string()),
        )]);
        assert!(!daemon_identity_from_dbus(&map, "0.4.0", "build-a").compatible);

        map.insert(
            dbus_keys::daemon_info::API_VERSION.to_string(),
            ov("1".to_string()),
        );
        assert!(!daemon_identity_from_dbus(&map, "0.4.0", "build-a").compatible);

        map.remove(dbus_keys::daemon_info::PACKAGE_VERSION);
        map.insert(
            dbus_keys::daemon_info::API_VERSION.to_string(),
            OwnedValue::from(u64::from(dbus_keys::DAEMON_API_VERSION)),
        );
        assert!(!daemon_identity_from_dbus(&map, "0.4.0", "build-a").compatible);

        map.insert(
            dbus_keys::daemon_info::PACKAGE_VERSION.to_string(),
            ov("0.4.0".to_string()),
        );
        map.insert(
            dbus_keys::daemon_info::BUILD_ID.to_string(),
            ov("build-a".to_string()),
        );
        map.insert(
            dbus_keys::daemon_info::API_VERSION.to_string(),
            OwnedValue::from(u64::from(dbus_keys::DAEMON_API_VERSION + 1)),
        );
        assert!(!daemon_identity_from_dbus(&map, "0.4.0", "build-a").compatible);
        map.insert(
            dbus_keys::daemon_info::API_VERSION.to_string(),
            OwnedValue::from(u64::from(dbus_keys::DAEMON_API_VERSION)),
        );
        map.insert(
            dbus_keys::daemon_info::BUILD_ID.to_string(),
            ov("build-a".to_string()),
        );
        map.insert("future_optional_field".to_string(), ov(true));
        assert!(daemon_identity_from_dbus(&map, "0.4.0", "build-a").compatible);
    }

    #[test]
    fn installation_health_excludes_optional_provider_availability() {
        let daemon = DaemonIdentity {
            api_version: Some(dbus_keys::DAEMON_API_VERSION),
            package_version: Some("0.3.0".to_string()),
            build_id: Some("build-a".to_string()),
            connected: true,
            compatible: true,
            detail: "ready".to_string(),
        };
        let mut privileged = PrivilegedStatus::unavailable(true, true);
        privileged.system_bus_connected = true;
        privileged.privileged_helper_installed = true;
        privileged.privileged_helper_reachable = true;
        privileged.privileged_helper_compatible = true;
        privileged.polkit_available = true;

        assert_eq!(
            installation_health(&daemon, Some(&privileged)),
            InstallationHealth::Ready
        );
    }

    #[test]
    fn daemon_restart_command_is_fixed_and_current_user_only() {
        let command = current_user_daemon_restart_command();
        assert_eq!(command.get_program(), "systemctl");
        assert_eq!(
            command
                .get_args()
                .map(|argument| argument.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            [
                "--user",
                "--no-ask-password",
                "restart",
                "rog-helperd.service"
            ]
        );
    }

    #[test]
    fn legacy_daemon_termination_is_exact_and_current_user_only() {
        assert!(is_rog_helper_daemon_executable(Path::new(
            "/usr/bin/rog-helperd"
        )));
        assert!(is_rog_helper_daemon_executable(Path::new(
            "/usr/bin/rog-helperd (deleted)"
        )));
        assert!(!is_rog_helper_daemon_executable(Path::new(
            "/usr/bin/rog-helper-ui"
        )));

        let command = current_user_daemon_terminate_command(&[123, 456])
            .expect("non-empty PID list should produce a command");
        assert_eq!(command.get_program(), "/bin/kill");
        assert_eq!(
            command
                .get_args()
                .map(|argument| argument.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            ["-TERM", "123", "456"]
        );
        assert!(current_user_daemon_terminate_command(&[]).is_none());
    }

    #[test]
    fn reusable_access_states_distinguish_backend_permission_and_hardware() {
        assert_eq!(
            feature_access_ui_state(&FeatureAvailability::new(
                FeatureAccessState::MissingBackend,
                "supergfxd is required",
            )),
            AccessUiState::BackendMissing
        );
        assert_eq!(
            feature_access_ui_state(&FeatureAvailability::new(
                FeatureAccessState::PermissionDenied,
                "read only",
            )),
            AccessUiState::ReadOnly
        );
        assert_eq!(
            feature_access_ui_state(&FeatureAvailability::new(
                FeatureAccessState::Unsupported,
                "unsupported",
            )),
            AccessUiState::UnsupportedHardware
        );
    }

    #[test]
    fn cpu_unlock_label_is_limited_to_controls_that_need_authorization() {
        let mut caps = CpuCaps::unknown();
        caps.control_access.push(CpuControlAccess {
            kind: CpuControlKind::Governor,
            status: CpuAccessState::AuthorizationRequired,
            reason: "Administrator access required".to_string(),
            direct_write: false,
            privileged_write: true,
            authorization: CpuAuthorization::Required,
            paths: Vec::new(),
        });

        assert!(cpu_controls_require_authorization(
            &caps,
            &[CpuControlKind::Governor]
        ));
        assert!(!cpu_controls_require_authorization(
            &caps,
            &[CpuControlKind::Boost]
        ));
    }

    #[test]
    fn privilege_failures_have_distinct_user_messages() {
        assert!(friendly_action_error("Authentication was cancelled")
            .starts_with("Authentication was cancelled."));
        assert!(
            friendly_action_error("keyboard lighting: Administrator authorization was denied")
                .starts_with("Administrator authorization was denied.")
        );
        assert!(
            friendly_action_error("the privileged fan helper is unavailable")
                .contains("not installed or is unavailable")
        );
        assert!(friendly_action_error("GPU mode control requires supergfxd")
            .starts_with("GPU mode switching requires supergfxd."));
        assert!(
            friendly_action_error("battery limit control requires asusd")
                .starts_with("Charge-limit control requires asusd.")
        );
    }

    #[test]
    fn caps_from_dbus_parses_feature_access_status_and_reason_keys() {
        let mut map = HashMap::new();
        map.insert(
            dbus_keys::feature_access_status_key(dbus_keys::PROFILE_ACCESS_PREFIX),
            ov("available".to_string()),
        );
        map.insert(
            dbus_keys::feature_access_reason_key(dbus_keys::PROFILE_ACCESS_PREFIX),
            ov("Performance profiles are available through asusd.".to_string()),
        );
        map.insert(
            dbus_keys::feature_access_status_key(dbus_keys::CHARGE_LIMIT_ACCESS_PREFIX),
            ov("missing_backend".to_string()),
        );
        map.insert(
            dbus_keys::feature_access_reason_key(dbus_keys::CHARGE_LIMIT_ACCESS_PREFIX),
            ov("Install and start asusd to enable charge-limit control.".to_string()),
        );
        map.insert(
            dbus_keys::feature_access_status_key(dbus_keys::GPU_MODE_ACCESS_PREFIX),
            ov("temporarily_unavailable".to_string()),
        );
        map.insert(
            dbus_keys::feature_access_reason_key(dbus_keys::GPU_MODE_ACCESS_PREFIX),
            ov("GPU mode switching needs supergfxd, but the system backend could not be reached right now.".to_string()),
        );
        map.insert(
            dbus_keys::caps::GPU_BACKEND.to_string(),
            ov("supergfxd".to_string()),
        );
        map.insert(
            dbus_keys::caps::GPU_SUPPORTED_MODES.to_string(),
            ov(vec!["Hybrid".to_string(), "Vfio".to_string()]),
        );
        map.insert(
            dbus_keys::caps::GPU_EXTERNAL_AUTHORIZATION.to_string(),
            ov("external_service".to_string()),
        );
        map.insert(
            dbus_keys::caps::GPU_SWITCH_STATE.to_string(),
            ov("reboot_required".to_string()),
        );
        map.insert(
            dbus_keys::caps::GPU_SWITCH_HINT.to_string(),
            ov("Reboot required to complete the pending GPU switch.".to_string()),
        );
        map.insert(
            dbus_keys::caps::REQUIRES_REBOOT_FOR_GPU_SWITCH.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::feature_access_status_key(dbus_keys::KBD_BACKLIGHT_ACCESS_PREFIX),
            ov("permission_denied".to_string()),
        );
        map.insert(
            dbus_keys::feature_access_reason_key(dbus_keys::KBD_BACKLIGHT_ACCESS_PREFIX),
            ov(
                "Keyboard backlight is detected, but writes are blocked for the current user."
                    .to_string(),
            ),
        );

        let caps = caps_from_dbus(&map);

        assert_eq!(caps.profile_access.status, FeatureAccessState::Available);
        assert_eq!(
            caps.charge_limit_access.status,
            FeatureAccessState::MissingBackend
        );
        assert_eq!(
            caps.gpu_mode_access.status,
            FeatureAccessState::TemporarilyUnavailable
        );
        assert_eq!(
            caps.kbd_backlight_access.status,
            FeatureAccessState::PermissionDenied
        );
        assert_eq!(
            caps.gpu_mode_access.reason,
            "GPU mode switching needs supergfxd, but the system backend could not be reached right now."
        );
        assert_eq!(caps.gpu_backend, "supergfxd");
        assert_eq!(caps.gpu_supported_modes, vec!["Hybrid", "Vfio"]);
        assert_eq!(caps.gpu_external_authorization, "external_service");
        assert_eq!(caps.gpu_switch_state, GpuSwitchState::RebootRequired);
        assert!(caps.requires_reboot_for_gpu_switch);
    }

    #[test]
    fn gpu_mode_selection_uses_only_backend_reported_modes() {
        let modes = vec![
            "Integrated".to_string(),
            "Hybrid".to_string(),
            "AsusMuxDgpu".to_string(),
        ];
        assert_eq!(gpu_mode_index_in_supported("Hybrid", &modes), Some(1));
        assert_eq!(gpu_mode_index_in_supported("Dedicated", &modes), Some(2));
        assert_eq!(gpu_mode_index_in_supported("Vfio", &modes), None);
    }

    #[test]
    fn lighting_from_dbus_parses_explicit_backend_capabilities() {
        let mut map = HashMap::new();
        map.insert("backend".to_string(), ov("verified-aura".to_string()));
        map.insert(
            "backend_kind".to_string(),
            ov("native-aura-hid".to_string()),
        );
        map.insert("device".to_string(), ov("test-endpoint".to_string()));
        map.insert("can_set".to_string(), OwnedValue::from(true));
        map.insert("direct_writable".to_string(), OwnedValue::from(false));
        map.insert("privileged_writable".to_string(), OwnedValue::from(true));
        map.insert("authorization_required".to_string(), OwnedValue::from(true));
        map.insert("authorization".to_string(), ov("not_checked".to_string()));
        map.insert(
            dbus_keys::lighting::PRIVILEGED_HELPER_INSTALLED.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::lighting::PRIVILEGED_HELPER_REACHABLE.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::lighting::PRIVILEGED_HELPER_COMPATIBLE.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::lighting::POLKIT_AVAILABLE.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::lighting::PRIVILEGED_LIGHTING_CATEGORY_AVAILABLE.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::lighting::WRITE_PATH_READY.to_string(),
            OwnedValue::from(true),
        );
        map.insert("supports_brightness".to_string(), OwnedValue::from(false));
        map.insert("supports_modes".to_string(), OwnedValue::from(true));
        map.insert("supports_rgb".to_string(), OwnedValue::from(true));
        map.insert("supports_argb".to_string(), OwnedValue::from(false));
        map.insert("supports_zones".to_string(), OwnedValue::from(true));
        map.insert("supports_per_key".to_string(), OwnedValue::from(false));
        map.insert("supports_speed".to_string(), OwnedValue::from(true));
        map.insert("secondary_rgb_hex".to_string(), ov("#001122".to_string()));
        map.insert(
            "supported_modes".to_string(),
            ov(vec!["Static".to_string(), "Breathe".to_string()]),
        );
        map.insert(
            "supported_speeds".to_string(),
            ov(vec!["Medium".to_string()]),
        );
        map.insert("speed".to_string(), ov("Medium".to_string()));
        map.insert(
            "supported_directions".to_string(),
            ov(vec!["Left".to_string(), "Right".to_string()]),
        );
        map.insert("direction".to_string(), ov("Left".to_string()));
        map.insert(
            "supported_zones".to_string(),
            ov(vec!["Keyboard".to_string()]),
        );
        map.insert("active_zone".to_string(), ov("Keyboard".to_string()));
        map.insert(
            "apply_outcome".to_string(),
            ov("accepted_no_readback".to_string()),
        );

        let lighting = lighting_from_dbus(map).expect("lighting state should parse");
        assert!(!lighting.supports_brightness);
        assert!(lighting.supports_modes);
        assert!(lighting.supports_rgb);
        assert!(!lighting.supports_argb);
        assert!(lighting.supports_zones);
        assert!(!lighting.supports_per_key);
        assert!(lighting.supports_speed);
        assert_eq!(lighting.backend_kind, "native-aura-hid");
        assert!(!lighting.direct_writable);
        assert!(lighting.privileged_writable);
        assert!(lighting.authorization_required);
        assert_eq!(lighting.authorization, "not_checked");
        assert!(lighting.privileged_helper_installed);
        assert!(lighting.privileged_helper_reachable);
        assert!(lighting.privileged_helper_compatible);
        assert!(lighting.polkit_available);
        assert!(lighting.privileged_lighting_category_available);
        assert!(lighting.write_path_ready);
        assert_eq!(lighting.supported_modes, ["Static", "Breathe"]);
        assert_eq!(lighting.supported_speeds, ["Medium"]);
        assert_eq!(lighting.speed.as_deref(), Some("Medium"));
        assert_eq!(lighting.supported_directions, ["Left", "Right"]);
        assert_eq!(lighting.direction.as_deref(), Some("Left"));
        assert_eq!(lighting.supported_zones, ["Keyboard"]);
        assert_eq!(lighting.active_zone.as_deref(), Some("Keyboard"));
        assert_eq!(lighting.secondary_rgb_hex.as_deref(), Some("#001122"));
        assert_eq!(
            lighting.apply_outcome.as_deref(),
            Some("accepted_no_readback")
        );
    }

    #[test]
    fn lighting_request_encoder_keeps_effect_fields_optional() {
        let brightness_only = lighting_request_to_dbus(PendingLighting {
            brightness: Some(2),
            mode: None,
            rgb_hex: None,
            secondary_rgb_hex: None,
            speed: None,
            direction: None,
            zone: None,
        });
        assert_eq!(brightness_only.len(), 1);
        assert_eq!(
            dbus_decode::unsigned(&brightness_only, dbus_keys::lighting::BRIGHTNESS),
            Some(2)
        );

        let effect = lighting_request_to_dbus(PendingLighting {
            brightness: None,
            mode: Some("Breathe".to_string()),
            rgb_hex: Some("#FF0000".to_string()),
            secondary_rgb_hex: Some("#0000FF".to_string()),
            speed: Some("Fast".to_string()),
            direction: Some("Left".to_string()),
            zone: Some("Keyboard".to_string()),
        });
        assert_eq!(
            dbus_decode::string(&effect, dbus_keys::lighting::SECONDARY_RGB_HEX).as_deref(),
            Some("#0000FF")
        );
        assert_eq!(
            dbus_decode::string(&effect, dbus_keys::lighting::SPEED).as_deref(),
            Some("Fast")
        );
        assert_eq!(
            dbus_decode::string(&effect, dbus_keys::lighting::DIRECTION).as_deref(),
            Some("Left")
        );
        assert_eq!(
            dbus_decode::string(&effect, "zone").as_deref(),
            Some("Keyboard")
        );
    }

    #[test]
    fn effect_specific_controls_are_conservative() {
        assert!(lighting_mode_supports_primary_colour("Static"));
        assert!(!lighting_mode_supports_primary_colour("Rainbow Cycle"));
        assert!(lighting_mode_supports_secondary_colour("Breathe"));
        assert!(!lighting_mode_supports_secondary_colour("Static"));
        assert!(lighting_mode_supports_speed("Rainbow Cycle"));
        assert!(!lighting_mode_supports_speed("Static"));
        assert!(lighting_mode_supports_direction("Rainbow Wave"));
        assert!(!lighting_mode_supports_direction("Rainbow Cycle"));
    }

    #[test]
    fn native_g615jm_lighting_does_not_claim_multi_zone_or_per_key_support() {
        let mut map = HashMap::new();
        map.insert(
            dbus_keys::lighting::BACKEND_KIND.to_string(),
            ov("native-aura-hid".to_string()),
        );
        map.insert(
            dbus_keys::lighting::SUPPORTS_RGB.to_string(),
            OwnedValue::from(true),
        );
        let info = lighting_from_dbus(map).expect("lighting capability map should decode");
        assert!(lighting_topology_capability_text(&info, true).contains("Not supported"));
        assert!(lighting_topology_capability_text(&info, false).contains("not supported"));
        assert!(lighting_preview_caption(&info).contains("Single-target RGB"));
    }

    #[test]
    fn lighting_draft_stages_only_effect_relevant_fields() {
        let mut map = HashMap::new();
        map.insert("can_set".to_string(), OwnedValue::from(true));
        map.insert("supports_brightness".to_string(), OwnedValue::from(true));
        map.insert("supports_modes".to_string(), OwnedValue::from(true));
        map.insert("supports_rgb".to_string(), OwnedValue::from(true));
        map.insert("supports_speed".to_string(), OwnedValue::from(true));
        map.insert("supports_zones".to_string(), OwnedValue::from(false));
        let info = lighting_from_dbus(map).expect("lighting map should decode");
        let draft = LightingDraft {
            brightness: 2,
            mode: "Rainbow Wave".to_string(),
            rgb_hex: "#FF0000".to_string(),
            secondary_rgb_hex: "#0000FF".to_string(),
            speed: Some("Fast".to_string()),
            direction: Some("Left".to_string()),
            zone: None,
        };

        let pending = draft.to_pending(&info);
        assert_eq!(pending.brightness, Some(2));
        assert_eq!(pending.mode.as_deref(), Some("Rainbow Wave"));
        assert_eq!(pending.rgb_hex, None);
        assert_eq!(pending.secondary_rgb_hex, None);
        assert_eq!(pending.speed.as_deref(), Some("Fast"));
        assert_eq!(pending.direction.as_deref(), Some("Left"));
    }

    #[test]
    fn native_physical_validation_gate_preserves_brightness_and_other_backends() {
        let mut map = HashMap::new();
        map.insert(
            dbus_keys::lighting::BACKEND_KIND.to_string(),
            ov("native-aura-hid".to_string()),
        );
        map.insert(
            dbus_keys::lighting::STATUS.to_string(),
            ov("physical_validation_required".to_string()),
        );
        map.insert(
            dbus_keys::lighting::CAN_SET.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::lighting::SUPPORTS_BRIGHTNESS.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::lighting::SUPPORTS_MODES.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::lighting::DIRECT_WRITABLE.to_string(),
            OwnedValue::from(false),
        );
        map.insert(
            dbus_keys::lighting::PRIVILEGED_WRITABLE.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::lighting::AUTHORIZATION_REQUIRED.to_string(),
            OwnedValue::from(true),
        );
        map.insert(
            dbus_keys::lighting::AUTHORIZATION.to_string(),
            ov("not_checked".to_string()),
        );
        map.insert(
            dbus_keys::lighting::SUPPORTS_RGB.to_string(),
            OwnedValue::from(false),
        );
        let native = lighting_from_dbus(map).expect("native lighting state should decode");
        assert!(!native.supports_rgb);
        assert!(lighting_rgb_hardware_supported(&native));
        let draft = LightingDraft {
            brightness: 2,
            mode: "Static".to_string(),
            rgb_hex: "#FF0000".to_string(),
            secondary_rgb_hex: "#0000FF".to_string(),
            speed: None,
            direction: None,
            zone: None,
        };

        assert!(native_rgb_write_blocked(&native));
        assert_eq!(
            lighting_privileged_access_state(None, Some(&native), &DeviceCaps::unknown()),
            AccessUiState::AvailableWithAdministrator
        );
        assert_eq!(
            lighting_device_control_label(&native),
            "Keyboard brightness only · RGB validation required"
        );
        assert!(!lighting_effect_controls_writable(&native));
        assert!(native.supports_brightness && native.can_set);
        let pending = draft.to_pending(&native);
        assert_eq!(pending.brightness, Some(2));
        assert_eq!(pending.mode, None);
        assert_eq!(pending.rgb_hex, None);
        assert!(lighting_readiness_message(&native)
            .contains("Native RGB control is unavailable pending physical hardware validation."));
        assert!(
            lighting_mode_subtitle(Some(&native), &FeatureAvailability::unknown())
                .contains("physical validation")
        );
        assert!(
            lighting_rgb_subtitle(Some(&native), &FeatureAvailability::unknown())
                .contains("RGB hardware is detected")
        );
        assert!(lighting_preview_caption(&native).contains("Local preview only"));
        assert!(lighting_apply_allowed(
            true, true, true, true, false, false, true
        ));
        assert!(!lighting_apply_allowed(
            true, true, true, true, false, false, false
        ));

        let mut asusd_map = HashMap::new();
        asusd_map.insert(
            dbus_keys::lighting::BACKEND_KIND.to_string(),
            ov("asusd-aura".to_string()),
        );
        asusd_map.insert(
            dbus_keys::lighting::STATUS.to_string(),
            ov("physical_validation_required".to_string()),
        );
        asusd_map.insert(
            dbus_keys::lighting::CAN_SET.to_string(),
            OwnedValue::from(true),
        );
        asusd_map.insert(
            dbus_keys::lighting::SUPPORTS_MODES.to_string(),
            OwnedValue::from(true),
        );
        asusd_map.insert(
            dbus_keys::lighting::SUPPORTS_RGB.to_string(),
            OwnedValue::from(true),
        );
        let asusd = lighting_from_dbus(asusd_map).expect("asusd lighting state should decode");
        assert!(!native_rgb_write_blocked(&asusd));
        assert!(lighting_effect_controls_writable(&asusd));
        assert_eq!(draft.to_pending(&asusd).mode.as_deref(), Some("Static"));
        assert_eq!(
            lighting_device_control_label(&native),
            "Keyboard brightness only · RGB validation required"
        );
        assert_eq!(lighting_device_control_label(&asusd), "Available");
        let mut unsupported_native = native.clone();
        unsupported_native.supports_rgb = false;
        unsupported_native.status = "rgb_unsupported".to_string();
        assert!(!native_rgb_validation_required(&unsupported_native));
        assert!(!lighting_rgb_hardware_supported(&unsupported_native));
        assert_eq!(
            lighting_device_control_label(&unsupported_native),
            "RGB unsupported"
        );
    }

    #[test]
    fn battery_limit_description_names_the_selected_backend() {
        assert_eq!(
            battery_limit_backend_description("power_supply_sysfs", true, false),
            "Standard Linux power-supply charge threshold; changes use direct access."
        );
        assert_eq!(battery_limit_backend_description("power_supply_sysfs", false, true),
            "Standard Linux power-supply charge threshold; administrator authentication is requested on Apply.");
        assert_eq!(
            battery_limit_backend_description("asusd", false, false),
            "Charge-limit changes are provided by the optional asusd service."
        );
        assert_eq!(
            battery_limit_backend_description("none", false, false),
            "Charge-limit control is unavailable on the detected backend."
        );
    }

    #[test]
    fn lighting_draft_stale_poll_preserves_every_staged_control() {
        let baseline = LightingDraft {
            brightness: 1,
            mode: "Static".to_string(),
            rgb_hex: "#112233".to_string(),
            secondary_rgb_hex: "#445566".to_string(),
            speed: Some("Medium".to_string()),
            direction: Some("Left".to_string()),
            zone: Some("Keyboard".to_string()),
        };
        let staged = LightingDraft {
            brightness: 3,
            mode: "Rainbow Wave".to_string(),
            rgb_hex: "#FF0000".to_string(),
            secondary_rgb_hex: "#00FF00".to_string(),
            speed: Some("Fast".to_string()),
            direction: Some("Right".to_string()),
            zone: Some("Logo".to_string()),
        };

        assert!(!should_sync_lighting_draft(
            Some(&baseline),
            Some(&staged),
            &baseline,
            false,
            false,
        ));

        let after_stale_poll = staged.clone();
        assert_eq!(after_stale_poll.brightness, 3);
        assert_eq!(after_stale_poll.mode, "Rainbow Wave");
        assert_eq!(after_stale_poll.rgb_hex, "#FF0000");
        assert_eq!(after_stale_poll.secondary_rgb_hex, "#00FF00");
        assert_eq!(after_stale_poll.speed.as_deref(), Some("Fast"));
        assert_eq!(after_stale_poll.direction.as_deref(), Some("Right"));
        assert_eq!(after_stale_poll.zone.as_deref(), Some("Logo"));
    }

    #[test]
    fn lighting_readiness_explains_each_privileged_gate() {
        let base_map = || {
            let mut map = HashMap::new();
            map.insert("supports_rgb".to_string(), OwnedValue::from(true));
            map
        };
        let decode = |overrides: &[(&str, bool)]| {
            let mut map = base_map();
            for (key, value) in overrides {
                map.insert((*key).to_string(), OwnedValue::from(*value));
            }
            lighting_from_dbus(map).expect("lighting map should decode")
        };

        assert_eq!(
            lighting_readiness_message(&decode(&[])),
            "Privileged lighting helper is not installed"
        );
        assert_eq!(
            lighting_readiness_message(&decode(&[(
                dbus_keys::lighting::PRIVILEGED_HELPER_INSTALLED,
                true,
            )])),
            "Privileged lighting service is not reachable"
        );
        let ready = decode(&[
            (dbus_keys::lighting::PRIVILEGED_HELPER_INSTALLED, true),
            (dbus_keys::lighting::PRIVILEGED_HELPER_REACHABLE, true),
            (dbus_keys::lighting::PRIVILEGED_HELPER_COMPATIBLE, true),
            (dbus_keys::lighting::POLKIT_AVAILABLE, true),
            (
                dbus_keys::lighting::PRIVILEGED_LIGHTING_CATEGORY_AVAILABLE,
                true,
            ),
            (dbus_keys::lighting::WRITE_PATH_READY, true),
        ]);
        assert_eq!(
            lighting_readiness_message(&ready),
            "Lighting telemetry is available, but controls are read-only"
        );
    }

    #[test]
    fn ui_hex_validation_requires_hash_rrggbb() {
        assert!(rgb_hex_to_rgba("#FF2A55").is_some());
        assert!(rgb_hex_to_rgba("#ff2a55").is_some());
        assert!(rgb_hex_to_rgba("FF2A55").is_none());
        assert!(rgb_hex_to_rgba("#FFF").is_none());
        assert!(rgb_hex_to_rgba("#GG0000").is_none());
    }

    #[test]
    fn missing_capability_fields_remain_disabled() {
        let mut map = HashMap::new();
        map.insert("future_fan_write_capability".to_string(), ov(true));
        map.insert(
            dbus_keys::caps::HAS_FAN_CURVES.to_string(),
            ov("true".to_string()),
        );
        let caps = caps_from_dbus(&map);
        let lighting = lighting_from_dbus(HashMap::new()).expect("map should decode");

        assert!(!caps.has_profiles);
        assert!(!caps.has_aura);
        assert_eq!(caps.profile_access.status, FeatureAccessState::Unknown);
        assert!(!lighting.can_set);
        assert!(!lighting.supports_brightness);
        assert!(!lighting.supports_rgb);
        assert_eq!(lighting.max_brightness, 0);
    }

    #[test]
    fn telemetry_from_dbus_parses_structured_fan_rows() {
        let mut fan_row = HashMap::new();
        fan_row.insert(
            dbus_keys::FAN_ROW_HWMON_DEVICE_KEY.to_string(),
            ov("hwmon4".to_string()),
        );
        fan_row.insert(
            dbus_keys::FAN_ROW_HWMON_PATH_KEY.to_string(),
            ov("/sys/class/hwmon/hwmon4".to_string()),
        );
        fan_row.insert(
            dbus_keys::FAN_ROW_INPUT_PATH_KEY.to_string(),
            ov("/sys/class/hwmon/hwmon4/fan2_input".to_string()),
        );
        fan_row.insert(
            dbus_keys::FAN_ROW_RAW_LABEL_KEY.to_string(),
            ov("gpu".to_string()),
        );
        fan_row.insert(
            dbus_keys::FAN_ROW_DISPLAY_LABEL_KEY.to_string(),
            ov("GPU Fan".to_string()),
        );
        fan_row.insert(
            dbus_keys::FAN_ROW_RPM_KEY.to_string(),
            OwnedValue::from(2875_u32),
        );

        let mut map = HashMap::new();
        map.insert("timestamp_ms".to_string(), OwnedValue::from(10_u64));
        map.insert("gpu_core_clock_mhz".to_string(), OwnedValue::from(2100_u64));
        map.insert("gpu_usage_percent".to_string(), OwnedValue::from(32.0_f64));
        map.insert(
            "gpu_vram_total_bytes".to_string(),
            OwnedValue::from(8_589_934_592_u64),
        );
        map.insert("gpu_name".to_string(), ov("NVIDIA Test GPU".to_string()));
        map.insert(
            "gpu_memory_clock_mhz".to_string(),
            OwnedValue::from(7000_u64),
        );
        map.insert(
            dbus_keys::TELEMETRY_FAN_ROWS_KEY.to_string(),
            ov(vec![fan_row]),
        );

        let telemetry = telemetry_from_dbus(map);
        let fan = telemetry.fan_rows.first().expect("fan row should parse");

        assert_eq!(fan.hwmon_device, "hwmon4");
        assert_eq!(fan.hwmon_path, "/sys/class/hwmon/hwmon4");
        assert_eq!(fan.input_path, "/sys/class/hwmon/hwmon4/fan2_input");
        assert_eq!(fan.raw_label.as_deref(), Some("gpu"));
        assert_eq!(fan.display_label, "GPU Fan");
        assert_eq!(fan.rpm, Some(2875));
        assert_eq!(fan.sampled_at_ms, 10);
        assert_eq!(fan.freshness, "fresh");
        assert!(fan.telemetry_available);
        assert_eq!(fan.telemetry_reason, "legacy_numeric");
        assert_eq!(telemetry.gpu_core_clock_mhz, Some(2100));
        assert_eq!(telemetry.gpu_memory_clock_mhz, Some(7000));
        assert_eq!(telemetry.gpu_usage_percent, Some(32.0));
        assert_eq!(telemetry.gpu_vram_total_bytes, Some(8_589_934_592));
        assert_eq!(telemetry.gpu_name.as_deref(), Some("NVIDIA Test GPU"));
    }

    #[test]
    fn telemetry_from_dbus_parses_optional_thermal_sensor_rows() {
        let mut row = HashMap::new();
        for (key, value) in [
            ("id", "acpi:thermal_zone0"),
            ("original_label", "x86_pkg_temp"),
            ("name", "x86_pkg_temp"),
            ("component", "unknown"),
            ("unit", "°C"),
            ("provider", "thermal:ACPI thermal zone"),
            ("availability", "available"),
            ("identity_confidence", "unknown"),
        ] {
            row.insert(key.to_string(), ov(value.to_string()));
        }
        row.insert("value".into(), OwnedValue::from(51.0_f64));
        row.insert("collected_at_ms".into(), OwnedValue::from(42_u64));
        let mut map = HashMap::new();
        map.insert(
            dbus_keys::TELEMETRY_THERMAL_SENSORS_KEY.into(),
            ov(vec![row]),
        );

        let telemetry = telemetry_from_dbus(map);
        let sensor = telemetry
            .thermal_sensors
            .first()
            .expect("thermal sensor should decode");
        assert_eq!(sensor.original_label, "x86_pkg_temp");
        assert_eq!(sensor.component, "unknown");
        assert_eq!(sensor.value, Some(51.0));
        assert_eq!(sensor.hardware_sample_age_ms, None);
    }

    #[test]
    fn telemetry_from_dbus_parses_bounded_thermal_diagnostics() {
        let row = HashMap::<String, OwnedValue>::from([
            ("timestamp_ms".into(), OwnedValue::from(123_u64)),
            ("source".into(), ov("cpu.package".to_string())),
            ("severity".into(), ov("information".to_string())),
            ("evidence".into(), ov("rise observed".to_string())),
            (
                "explanation".into(),
                ov("Rising temperature trend.".to_string()),
            ),
            ("limitations".into(), ov("Not a safety limit.".to_string())),
        ]);
        let map = HashMap::from([(
            dbus_keys::TELEMETRY_THERMAL_DIAGNOSTICS_KEY.into(),
            ov(vec![row]),
        )]);
        let telemetry = telemetry_from_dbus(map);
        let event = telemetry.thermal_diagnostics.first().unwrap();
        assert_eq!(event.timestamp_ms, 123);
        assert_eq!(event.source, "cpu.package");
        assert!(event.limitations.contains("Not a safety limit"));
    }

    #[test]
    fn telemetry_from_dbus_preserves_explicit_thermal_history_gaps() {
        let available = HashMap::<String, OwnedValue>::from([
            ("timestamp_ms".into(), OwnedValue::from(10_u64)),
            ("value".into(), OwnedValue::from(55.0_f64)),
        ]);
        let missing = HashMap::<String, OwnedValue>::from([(
            "timestamp_ms".into(),
            OwnedValue::from(11_u64),
        )]);
        let window = HashMap::<String, OwnedValue>::from([
            ("range_seconds".into(), OwnedValue::from(60_u64)),
            (
                "points".into(),
                ov(vec![available.clone(), missing.clone()]),
            ),
        ]);
        let row = HashMap::<String, OwnedValue>::from([
            ("sensor_id".into(), ov("cpu.package".to_string())),
            ("sample_count".into(), OwnedValue::from(1_u64)),
            ("unavailable_count".into(), OwnedValue::from(1_u64)),
            ("minimum".into(), OwnedValue::from(55.0_f64)),
            ("maximum".into(), OwnedValue::from(55.0_f64)),
            ("average".into(), OwnedValue::from(55.0_f64)),
            ("windows".into(), ov(vec![window])),
        ]);
        let map = HashMap::from([(
            dbus_keys::TELEMETRY_THERMAL_HISTORY_KEY.into(),
            ov(vec![row]),
        )]);

        let telemetry = telemetry_from_dbus(map);
        let history = telemetry.thermal_history.first().unwrap();
        assert_eq!(history.sensor_id, "cpu.package");
        assert_eq!(history.stats.unavailable_count, 1);
        assert!(history.points.is_empty());
        assert_eq!(history.windows[0].range_seconds, 60);
        assert_eq!(history.windows[0].points.len(), 2);
    }

    #[test]
    fn telemetry_from_dbus_decodes_rpm_units_and_selected_window_statistics() {
        let window = HashMap::<String, OwnedValue>::from([
            ("range_seconds".into(), OwnedValue::from(60_u64)),
            ("minimum".into(), OwnedValue::from(0.0_f64)),
            ("maximum".into(), OwnedValue::from(1200.0_f64)),
            ("average".into(), OwnedValue::from(600.0_f64)),
            ("sample_count".into(), OwnedValue::from(2_u64)),
            ("unavailable_count".into(), OwnedValue::from(1_u64)),
            (
                "points".into(),
                ov(Vec::<HashMap<String, OwnedValue>>::new()),
            ),
        ]);
        let row = HashMap::<String, OwnedValue>::from([
            ("sensor_id".into(), ov("fan.rpm.asus-wmi:cpu".to_string())),
            ("metric".into(), ov("fan_rpm".to_string())),
            ("sample_count".into(), OwnedValue::from(2_u64)),
            ("unavailable_count".into(), OwnedValue::from(1_u64)),
            ("windows".into(), ov(vec![window])),
        ]);
        let telemetry = telemetry_from_dbus(HashMap::from([(
            dbus_keys::TELEMETRY_THERMAL_HISTORY_KEY.into(),
            ov(vec![row]),
        )]));
        let history = telemetry.thermal_history.first().unwrap();
        assert_eq!(history.metric, ThermalHistoryMetric::FanRpm);
        assert_eq!(history.windows[0].stats.minimum, Some(0.0));
        assert_eq!(history.windows[0].stats.sample_count, 2);
        assert_eq!(history.windows[0].stats.unavailable_count, 1);
    }

    #[test]
    fn thermal_telemetry_decode_fixture_benchmark() {
        use std::time::Instant;

        let sensors = (0..128)
            .map(|index| {
                HashMap::<String, OwnedValue>::from([
                    ("id".into(), ov(format!("hwmon:fixture:{index}:temp1"))),
                    ("original_label".into(), ov("fixture temperature")),
                    ("name".into(), ov("fixture")),
                    ("component".into(), ov("unknown")),
                    ("value".into(), OwnedValue::from(50.0_f64)),
                    ("unit".into(), ov("°C")),
                    ("provider".into(), ov("hwmon:fixture")),
                    ("collected_at_ms".into(), OwnedValue::from(42_u64)),
                    ("availability".into(), ov("available")),
                    ("identity_confidence".into(), ov("medium")),
                ])
            })
            .collect::<Vec<_>>();
        let histories = (0..8)
            .map(|index| {
                let windows = (0..4)
                    .map(|range| {
                        let points = (0..60)
                            .map(|point| {
                                HashMap::<String, OwnedValue>::from([
                                    ("timestamp_ms".into(), OwnedValue::from(point as u64)),
                                    ("value".into(), OwnedValue::from(50.0_f64)),
                                    ("break_before".into(), OwnedValue::from(point == 30)),
                                ])
                            })
                            .collect::<Vec<_>>();
                        HashMap::<String, OwnedValue>::from([
                            (
                                "range_seconds".into(),
                                OwnedValue::from([60, 300, 900, 3600][range]),
                            ),
                            ("minimum".into(), OwnedValue::from(45.0_f64)),
                            ("maximum".into(), OwnedValue::from(70.0_f64)),
                            ("average".into(), OwnedValue::from(55.0_f64)),
                            ("sample_count".into(), OwnedValue::from(59_u64)),
                            ("unavailable_count".into(), OwnedValue::from(1_u64)),
                            ("points".into(), ov(points)),
                        ])
                    })
                    .collect::<Vec<_>>();
                HashMap::<String, OwnedValue>::from([
                    ("sensor_id".into(), ov(format!("fixture:{index}"))),
                    ("metric".into(), ov("temperature_celsius")),
                    ("minimum".into(), OwnedValue::from(45.0_f64)),
                    ("maximum".into(), OwnedValue::from(70.0_f64)),
                    ("average".into(), OwnedValue::from(55.0_f64)),
                    ("sample_count".into(), OwnedValue::from(3599_u64)),
                    ("unavailable_count".into(), OwnedValue::from(1_u64)),
                    ("windows".into(), ov(windows)),
                ])
            })
            .collect::<Vec<_>>();
        let diagnostics = (0..64)
            .map(|index| {
                HashMap::<String, OwnedValue>::from([
                    ("timestamp_ms".into(), OwnedValue::from(index as u64)),
                    ("source".into(), ov("cpu.package")),
                    ("severity".into(), ov("information")),
                    ("evidence".into(), ov("fixture trend")),
                    ("explanation".into(), ov("fixture event")),
                    ("limitations".into(), ov("advisory")),
                ])
            })
            .collect::<Vec<_>>();
        let map = HashMap::from([
            ("timestamp_ms".into(), OwnedValue::from(42_u64)),
            (dbus_keys::TELEMETRY_THERMAL_SENSORS_KEY.into(), ov(sensors)),
            (
                dbus_keys::TELEMETRY_THERMAL_HISTORY_KEY.into(),
                ov(histories),
            ),
            (
                dbus_keys::TELEMETRY_THERMAL_DIAGNOSTICS_KEY.into(),
                ov(diagnostics),
            ),
        ]);
        let mut samples = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            for _ in 0..100 {
                std::hint::black_box(telemetry_from_dbus(map.clone()));
            }
            samples.push(start.elapsed() / 100);
        }
        eprintln!("thermal max D-Bus map decode, 5 × 100: {samples:?}");
    }

    #[test]
    fn advanced_thermal_sensor_rows_preserve_unknown_mapping_and_unavailable_state() {
        let sensor = ThermalSensor {
            id: "hwmon:fixture:0:temp1".into(),
            original_label: "temp1".into(),
            name: "temp1".into(),
            component: "unknown".into(),
            value: None,
            unit: "°C".into(),
            provider: "hwmon:fixture".into(),
            collected_at_ms: 1,
            last_successful_at_ms: None,
            hardware_sample_age_ms: None,
            availability: "permission_denied".into(),
            identity_confidence: "unknown".into(),
            diagnostic_reason: Some("permission denied".into()),
        };
        let history = ThermalHistorySnapshot {
            sensor_id: sensor.id.clone(),
            metric: ThermalHistoryMetric::TemperatureCelsius,
            points: vec![],
            stats: HistoryStats {
                minimum: None,
                maximum: None,
                average: None,
                sample_count: 0,
                unavailable_count: 3,
            },
            windows: vec![],
        };
        let rows = thermal_sensor_rows(&[sensor], &[history]);
        assert_eq!(rows[0].0, "hwmon:fixture:0:temp1");
        assert_eq!(rows[0].1, "temp1");
        assert!(rows[0].2.contains("Unavailable (permission_denied)"));
        assert!(rows[0].2.contains("component unknown"));
        assert!(rows[0].2.contains("source sample age unknown"));
        assert!(rows[0].2.contains("0 samples, 3 unavailable"));
    }

    #[test]
    fn advanced_sensor_rows_group_providers_and_sort_core_labels_numerically() {
        let sensor = |label: &str, provider: &str| ThermalSensor {
            id: format!("{provider}:{label}"),
            original_label: label.into(),
            name: label.into(),
            component: "cpu".into(),
            value: Some(50.0),
            unit: "°C".into(),
            provider: provider.into(),
            collected_at_ms: 1,
            last_successful_at_ms: Some(1),
            hardware_sample_age_ms: None,
            availability: "available".into(),
            identity_confidence: "medium".into(),
            diagnostic_reason: None,
        };
        let sensors = [
            sensor("Core 10", "hwmon:coretemp"),
            sensor("Core 2", "hwmon:coretemp"),
            sensor("temp1", "thermal:acpi"),
        ];
        let rows = thermal_sensor_rows(&sensors, &[]);
        assert_eq!(
            rows.iter().map(|row| row.1.as_str()).collect::<Vec<_>>(),
            ["Core 2", "Core 10", "temp1"]
        );
    }

    #[test]
    fn thermal_history_range_selection_preserves_gaps() {
        let series = ThermalHistorySnapshot {
            sensor_id: "cpu.package".into(),
            metric: ThermalHistoryMetric::TemperatureCelsius,
            points: vec![HistoryPoint {
                timestamp_ms: 1,
                value: Some(40.0),
                break_before: false,
            }],
            stats: HistoryStats::default(),
            windows: vec![ThermalHistoryWindow {
                range_seconds: 300,
                stats: HistoryStats::default(),
                points: vec![
                    HistoryPoint {
                        timestamp_ms: 1,
                        value: Some(40.0),
                        break_before: false,
                    },
                    HistoryPoint {
                        timestamp_ms: 2,
                        value: None,
                        break_before: false,
                    },
                    HistoryPoint {
                        timestamp_ms: 3,
                        value: Some(45.0),
                        break_before: true,
                    },
                ],
            }],
        };
        let histories = [series];
        let points = thermal_history_points(&histories, "cpu.package", 300);
        assert_eq!(points, histories[0].windows[0].points);
        let stats = thermal_history_stats_text(&histories, 300);
        assert!(stats.contains("CPU\nSession · min — · max — · avg —"));
        assert!(stats.contains("Selected 300s · chart points min 40.0 °C"));
    }

    #[test]
    fn recent_thermal_diagnostics_group_recurrences_and_keep_each_observation() {
        let event = |timestamp_ms, evidence: &str| ThermalDiagnosticEvent {
            timestamp_ms,
            source: "cpu.package".into(),
            severity: "information".into(),
            evidence: evidence.into(),
            explanation: "A rising temperature trend was observed.".into(),
            limitations: "Trend only.".into(),
        };
        let events = [
            event(1, "rose 5 °C"),
            event(2, "rose 7 °C"),
            event(3, "rose 8 °C"),
        ];
        let groups = group_recent_thermal_diagnostics(&events, 20);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 3);
        assert_eq!(groups[0][0].timestamp_ms, 3);
        assert_eq!(groups[0][2].evidence, "rose 5 °C");
        assert_eq!(group_recent_thermal_diagnostics(&events, 2)[0].len(), 2);
    }

    #[test]
    fn telemetry_from_dbus_preserves_missing_optional_fields() {
        let telemetry = telemetry_from_dbus(HashMap::new());

        assert_eq!(telemetry.gpu_temp_c, None);
        assert_eq!(telemetry.gpu_usage_percent, None);
        assert_eq!(telemetry.gpu_vram_total_bytes, None);
        assert_eq!(telemetry.power_source, None);
        assert_eq!(telemetry.battery_capacity, None);
        assert!(telemetry.fan_rows.is_empty());
    }

    #[test]
    fn battery_capacity_dbus_and_ui_preserve_units_and_reject_unavailable_pairs() {
        let mut map = HashMap::new();
        map.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_DESIGN.to_string(),
            OwnedValue::from(90.0_f64),
        );
        map.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_FULL.to_string(),
            OwnedValue::from(84.2_f64),
        );
        map.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_UNIT.to_string(),
            ov("Wh".to_string()),
        );

        let telemetry = telemetry_from_dbus(map.clone());
        assert_eq!(
            telemetry.battery_capacity,
            BatteryCapacity::new(90.0, 84.2, BatteryCapacityUnit::WattHours)
        );
        assert_eq!(
            battery_capacity_display(telemetry.battery_capacity, true),
            Some(("90.0".into(), "84.2".into(), "Wh"))
        );
        assert_eq!(
            battery_capacity_display(telemetry.battery_capacity, false),
            None
        );

        map.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_DESIGN.to_string(),
            OwnedValue::from(5_800.0_f64),
        );
        map.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_FULL.to_string(),
            OwnedValue::from(5_400.0_f64),
        );
        map.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_UNIT.to_string(),
            ov("mAh".to_string()),
        );
        let telemetry = telemetry_from_dbus(map.clone());
        assert_eq!(
            battery_capacity_display(telemetry.battery_capacity, true),
            Some(("5800.0".into(), "5400.0".into(), "mAh"))
        );

        map.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_UNIT.to_string(),
            ov("unsupported".to_string()),
        );
        assert_eq!(telemetry_from_dbus(map.clone()).battery_capacity, None);
        map.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_UNIT.to_string(),
            ov("Wh".to_string()),
        );
        map.remove(dbus_keys::telemetry::BATTERY_CAPACITY_FULL);
        assert_eq!(telemetry_from_dbus(map.clone()).battery_capacity, None);
        map.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_FULL.to_string(),
            OwnedValue::from(0.0_f64),
        );
        assert_eq!(telemetry_from_dbus(map.clone()).battery_capacity, None);
        map.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_FULL.to_string(),
            OwnedValue::from(f64::INFINITY),
        );
        assert_eq!(telemetry_from_dbus(map).battery_capacity, None);
        assert_eq!(telemetry_from_dbus(HashMap::new()).battery_capacity, None);
    }

    #[test]
    fn telemetry_from_dbus_does_not_fabricate_unknown_power_source() {
        let mut map = HashMap::new();
        map.insert(
            dbus_keys::telemetry::POWER_SOURCE.to_string(),
            ov("future-wire-value".to_string()),
        );

        assert_eq!(telemetry_from_dbus(map).power_source, None);
    }

    #[test]
    fn cpu_caps_from_dbus_parses_structured_control_access_rows() {
        let mut path_row = HashMap::new();
        path_row.insert(
            dbus_keys::CPU_PATH_PATH_KEY.to_string(),
            ov("/sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference".to_string()),
        );
        path_row.insert(
            dbus_keys::CPU_PATH_READABLE_KEY.to_string(),
            OwnedValue::from(true),
        );
        path_row.insert(
            dbus_keys::CPU_PATH_WRITABLE_KEY.to_string(),
            OwnedValue::from(false),
        );

        let mut control_row = HashMap::new();
        control_row.insert(
            dbus_keys::CPU_CONTROL_KIND_KEY.to_string(),
            ov(rog_core::CpuControlKind::Epp.as_str().to_string()),
        );
        control_row.insert(
            dbus_keys::CPU_CONTROL_STATUS_KEY.to_string(),
            ov(CpuAccessState::PermissionDenied.as_str().to_string()),
        );
        control_row.insert(
            dbus_keys::CPU_CONTROL_REASON_KEY.to_string(),
            ov("Energy Performance Preference paths are readable but not writable by the current user.".to_string()),
        );
        control_row.insert(
            dbus_keys::CPU_CONTROL_PATHS_KEY.to_string(),
            ov(vec![path_row]),
        );

        let mut map = HashMap::new();
        map.insert(
            dbus_keys::CPU_CONTROL_ACCESS_KEY.to_string(),
            ov(vec![control_row]),
        );

        let caps = cpu_caps_from_dbus(&map);
        let control = caps
            .control_access
            .first()
            .expect("control access row should parse");

        assert_eq!(control.kind, rog_core::CpuControlKind::Epp);
        assert_eq!(control.status, CpuAccessState::PermissionDenied);
        assert_eq!(
            control.reason,
            "Energy Performance Preference paths are readable but not writable by the current user."
        );
        assert_eq!(control.paths.len(), 1);
        assert_eq!(
            control.paths[0].path,
            "/sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference"
        );
        assert!(control.paths[0].readable);
        assert!(!control.paths[0].writable);
    }

    #[test]
    fn cpu_telemetry_from_dbus_supports_logical_cpu_id_and_core_id_alias() {
        let mut logical_row = HashMap::new();
        logical_row.insert(
            dbus_keys::CPU_LOGICAL_CPU_ID_KEY.to_string(),
            OwnedValue::from(3_u64),
        );
        logical_row.insert("online".to_string(), OwnedValue::from(true));

        let mut compat_row = HashMap::new();
        compat_row.insert(
            dbus_keys::CPU_CORE_ID_COMPAT_KEY.to_string(),
            OwnedValue::from(7_u64),
        );
        compat_row.insert("online".to_string(), OwnedValue::from(false));

        let mut map = HashMap::new();
        map.insert("timestamp_ms".to_string(), OwnedValue::from(99_u64));
        map.insert(
            dbus_keys::CPU_TELEMETRY_PER_CORE_KEY.to_string(),
            ov(vec![logical_row, compat_row]),
        );

        let cpu = cpu_telemetry_from_dbus(map);

        assert_eq!(cpu.per_core.len(), 2);
        assert_eq!(cpu.per_core[0].logical_cpu_id, 3);
        assert!(cpu.per_core[0].online);
        assert_eq!(cpu.per_core[1].logical_cpu_id, 7);
        assert!(!cpu.per_core[1].online);
    }

    #[test]
    fn parse_version_for_compare_handles_v_prefix_and_missing_patch() {
        let parsed = parse_version_for_compare("v0.16").expect("version should parse");
        assert_eq!(parsed.major, 0);
        assert_eq!(parsed.minor, 16);
        assert_eq!(parsed.patch, 0);

        let comparison = compare_versions("0.16.0", "v0.16");
        assert_eq!(comparison, Some(std::cmp::Ordering::Equal));
    }

    fn update_test_metadata() -> AppMetadata {
        AppMetadata {
            binary_name: "rog-helper-ui".to_string(),
            version: "0.4.0".to_string(),
            license: "MIT OR Apache-2.0".to_string(),
            authors: "test".to_string(),
            repository_url: Some("https://github.com/UdayaSri0/g-helper-linux".to_string()),
            maintainer_name: "test".to_string(),
            maintainer_url: None,
            issues_url: None,
        }
    }

    fn local_update_response(
        status: &'static str,
        headers: Vec<(&'static str, &'static str)>,
        body: Vec<u8>,
        chunked: bool,
        delay: Duration,
    ) -> (reqwest::Url, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = reqwest::Url::parse(&format!(
            "http://{}/repos/test/repo/releases/latest",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request);
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }

            let mut response = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
            for (name, value) in headers {
                response.push_str(&format!("{name}: {value}\r\n"));
            }
            if chunked {
                response.push_str("Transfer-Encoding: chunked\r\n\r\n");
                let _ = stream.write_all(response.as_bytes());
                for chunk in body.chunks(8192) {
                    if write!(stream, "{:X}\r\n", chunk.len()).is_err()
                        || stream.write_all(chunk).is_err()
                        || stream.write_all(b"\r\n").is_err()
                    {
                        return;
                    }
                }
                let _ = stream.write_all(b"0\r\n\r\n");
            } else {
                response.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        (url, worker)
    }

    fn update_test_client(timeout: Duration) -> reqwest::Client {
        build_github_client_with_timeouts("test", Duration::from_secs(1), timeout).unwrap()
    }

    #[test]
    fn update_request_limits_are_explicit_and_bounded() {
        assert_eq!(UPDATE_CONNECT_TIMEOUT, Duration::from_secs(5));
        assert_eq!(UPDATE_REQUEST_TIMEOUT, Duration::from_secs(20));
        assert_eq!(UPDATE_METADATA_MAX_BYTES, 1024 * 1024);
    }

    #[test]
    fn update_release_url_accepts_only_expected_github_release_pages() {
        let repository = "https://github.com/UdayaSri0/g-helper-linux";
        let valid = "https://github.com/UdayaSri0/g-helper-linux/releases/tag/v0.5.0";
        assert_eq!(
            validated_release_page_url(repository, valid)
                .unwrap()
                .as_str(),
            valid
        );

        for invalid in [
            "https://evil.example/UdayaSri0/g-helper-linux/releases/tag/v0.5.0",
            "https://github.com.evil.example/UdayaSri0/g-helper-linux/releases/latest",
            "javascript:alert(1)",
            "http://github.com/UdayaSri0/g-helper-linux/releases/latest",
            "https://github.com/other/repo/releases/latest",
            "https://@github.com/UdayaSri0/g-helper-linux/releases/latest",
            "https://user@github.com/UdayaSri0/g-helper-linux/releases/latest",
            "https://user:pass@github.com/UdayaSri0/g-helper-linux/releases/latest",
            "https://github.com:444/UdayaSri0/g-helper-linux/releases/latest",
            "https://github.com/UdayaSri0/g-helper-linux/releases/tag/a%2Fb",
            "https://github.com/UdayaSri0/g-helper-linux/releases/latest/extra",
            "https://github.com/UdayaSri0/g-helper-linux/releases/latest?download=1",
            "https://github.com/UdayaSri0/g-helper-linux/releases/latest#notes",
        ] {
            assert!(
                validated_release_page_url(repository, invalid).is_none(),
                "unexpectedly accepted {invalid}"
            );
        }
    }

    #[test]
    fn update_release_url_uses_validated_repository_fallback_for_untrusted_metadata() {
        let repository = "https://github.com/UdayaSri0/g-helper-linux";
        let fallback = "https://github.com/UdayaSri0/g-helper-linux/releases/latest";
        assert_eq!(
            release_page_url_for_update(Some(repository), Some("https://evil.example/release"))
                .unwrap()
                .as_str(),
            fallback
        );
        assert_eq!(
            release_page_url_for_update(Some(repository), None)
                .unwrap()
                .as_str(),
            fallback
        );
        assert!(release_page_url_for_update(Some("https://github.com/../repo"), None).is_none());
    }

    #[tokio::test]
    async fn update_fetch_parses_valid_release_metadata_from_local_fixture() {
        let body = br#"{"tag_name":"v0.5.0","html_url":"https://github.com/UdayaSri0/g-helper-linux/releases/tag/v0.5.0","body":"Release notes"}"#.to_vec();
        let (url, worker) = local_update_response("200 OK", vec![], body, false, Duration::ZERO);
        let release = fetch_github_release(&update_test_client(Duration::from_secs(1)), url)
            .await
            .unwrap();
        worker.join().unwrap();
        assert_eq!(release.tag_name, "v0.5.0");
        assert_eq!(
            release.html_url,
            "https://github.com/UdayaSri0/g-helper-linux/releases/tag/v0.5.0"
        );
        assert_eq!(release.body.as_deref(), Some("Release notes"));
    }

    #[tokio::test]
    async fn update_fetch_rejects_oversized_fixed_and_chunked_responses() {
        for chunked in [false, true] {
            let body = vec![b'x'; UPDATE_METADATA_MAX_BYTES + 1];
            let (url, worker) =
                local_update_response("200 OK", vec![], body, chunked, Duration::ZERO);
            let result =
                fetch_github_release(&update_test_client(Duration::from_secs(2)), url).await;
            worker.join().unwrap();
            assert!(result.unwrap_err().contains("too large"));
        }
    }

    #[tokio::test]
    async fn update_fetch_times_out_without_following_redirects() {
        let (url, worker) = local_update_response(
            "200 OK",
            vec![],
            br#"{"tag_name":"v0.5.0","html_url":"https://github.com/UdayaSri0/g-helper-linux/releases/latest"}"#.to_vec(),
            false,
            Duration::from_millis(100),
        );
        let result =
            fetch_github_release(&update_test_client(Duration::from_millis(20)), url).await;
        worker.join().unwrap();
        assert!(result.unwrap_err().contains("reach GitHub"));

        let (url, worker) = local_update_response(
            "302 Found",
            vec![("Location", "http://127.0.0.1:9/release")],
            vec![],
            false,
            Duration::ZERO,
        );
        let result = fetch_github_release(&update_test_client(Duration::from_secs(1)), url).await;
        worker.join().unwrap();
        assert!(result.unwrap_err().contains("redirect"));
    }

    #[tokio::test]
    async fn update_fetch_rejects_malformed_json_and_http_failures() {
        for (status, body, expected) in [
            (
                "200 OK",
                b"not json".to_vec(),
                "unexpected release response",
            ),
            (
                "500 Internal Server Error",
                b"{}".to_vec(),
                "GitHub returned 500",
            ),
        ] {
            let (url, worker) = local_update_response(status, vec![], body, false, Duration::ZERO);
            let result =
                fetch_github_release(&update_test_client(Duration::from_secs(1)), url).await;
            worker.join().unwrap();
            assert!(result.unwrap_err().contains(expected));
        }
    }

    #[test]
    fn failed_update_check_invalidates_cached_replacement_state() {
        let metadata = update_test_metadata();
        let previous = UpdateState {
            latest_version: Some("0.5.0".to_string()),
            release_notes_preview: Some("notes".to_string()),
            release_notes_full: Some("full notes".to_string()),
            release_page_url: Some("https://example.invalid/old-release".to_string()),
            update_action_label: "Update Now".to_string(),
            update_action_subtitle: "Replace the current binary.".to_string(),
            ..UpdateState::default()
        };

        let failed = update_check_failed_state(&metadata, "Unable to reach GitHub right now.");

        assert_eq!(failed.status_text, "Could not check for updates");
        assert_eq!(failed.update_action_label, update_action_label());
        assert!(failed.latest_version.is_none());
        assert!(failed.release_notes_full.is_none());
        assert_eq!(
            failed.release_page_url,
            fallback_release_page_url(metadata.repository_url.as_deref())
                .map(|url| url.to_string())
        );
        assert_ne!(failed.release_page_url, previous.release_page_url);
    }

    #[test]
    fn update_action_always_opens_manual_release_page() {
        assert!(UPDATE_SIGNATURE_REQUIRED_MESSAGE.contains("signed release manifest"));
        assert_eq!(update_action_label(), "Open Releases");
    }

    #[test]
    fn startup_and_offline_update_states_keep_manual_release_fallback_only() {
        let metadata = update_test_metadata();
        let startup = initial_update_state(&metadata);
        assert_eq!(startup.update_action_label, update_action_label());
        let fallback = fallback_release_page_url(metadata.repository_url.as_deref())
            .map(|url| url.to_string());
        assert_eq!(startup.release_page_url, fallback);

        let offline = update_check_failed_state(&metadata, "Unable to reach GitHub right now.");
        assert_eq!(offline.update_action_label, update_action_label());
        assert_eq!(offline.release_page_url, fallback);
    }

    #[test]
    fn github_repo_from_url_supports_https_and_ssh_forms() {
        assert_eq!(
            github_repo_from_url("https://github.com/UdayaSri0/g-helper-linux"),
            Some(("UdayaSri0".to_string(), "g-helper-linux".to_string()))
        );
        assert_eq!(
            github_repo_from_url("git@github.com:UdayaSri0/g-helper-linux.git"),
            Some(("UdayaSri0".to_string(), "g-helper-linux".to_string()))
        );
    }

    #[test]
    fn summary_from_state_includes_tray_hover_fields() {
        let mut telemetry = TelemetrySnapshot::empty_now(0);
        telemetry.power_source = Some(PowerSource::Ac);
        telemetry.battery_percent = Some(87.0);
        telemetry.cpu_temp_c = Some(61.3);
        telemetry.gpu_temp_c = Some(50.2);

        assert_eq!(
            summary_from_state(&telemetry, Some("Turbo"), Some("Hybrid")),
            "AC | 87% | CPU 61C | GPU 50C | Profile Turbo | Mode Hybrid"
        );
    }

    #[test]
    fn dashboard_summaries_only_include_reported_telemetry() {
        let mut cpu = CpuTelemetry::empty_now(0);
        cpu.usage_percent = Some(18.0);
        assert_eq!(cpu_dashboard_summary(&cpu), "18% utilisation");
        cpu.avg_freq_mhz = Some(1170.0);
        assert_eq!(cpu_dashboard_summary(&cpu), "18% utilisation · 1.17 GHz");

        let mut telemetry = TelemetrySnapshot::empty_now(0);
        telemetry.gpu_temp_c = Some(46.0);
        telemetry.gpu_core_clock_mhz = Some(2100);
        assert_eq!(
            gpu_dashboard_summary(&telemetry, None, true),
            "Telemetry available"
        );
        telemetry.gpu_usage_percent = Some(32.0);
        telemetry.gpu_vram_used_bytes = Some(2 * 1024 * 1024 * 1024);
        telemetry.gpu_vram_total_bytes = Some(8 * 1024 * 1024 * 1024);
        assert_eq!(
            gpu_dashboard_summary(&telemetry, Some("Hybrid"), true),
            "32% load · 2.0 / 8.0 GiB VRAM · Mode Hybrid"
        );
    }

    #[test]
    fn gpu_dashboard_utilization_does_not_require_temperature() {
        let mut telemetry = TelemetrySnapshot::empty_now(0);
        telemetry.gpu_usage_percent = Some(0.0);
        assert_eq!(gpu_dashboard_summary(&telemetry, None, true), "0% load");
        assert_eq!(
            gpu_dashboard_summary(&TelemetrySnapshot::empty_now(0), None, true),
            "Telemetry unavailable"
        );
        assert_eq!(
            gpu_dashboard_summary(&telemetry, None, false),
            "Daemon offline"
        );
    }

    #[test]
    fn gpu_history_visibility_tracks_finite_samples_through_expiry_and_recovery() {
        let mut temperatures = Vec::new();
        let mut utilization = Vec::new();
        assert!(!gpu_history_has_finite_samples(&temperatures, &utilization));

        temperatures.extend([f32::NAN, f32::INFINITY]);
        utilization.extend([f32::NAN, f32::NEG_INFINITY]);
        assert!(!gpu_history_has_finite_samples(&temperatures, &utilization));

        utilization.push(42.0);
        assert!(gpu_history_has_finite_samples(&temperatures, &utilization));
        utilization.clear();
        temperatures[0] = 51.0;
        assert!(gpu_history_has_finite_samples(&temperatures, &utilization));

        let mut rolling = vec![100.0];
        push_history(&mut rolling, None, 2);
        assert!(gpu_history_has_finite_samples(&[], &rolling));
        push_history(&mut rolling, None, 2);
        assert!(!gpu_history_has_finite_samples(&[], &rolling));
        push_history(&mut rolling, Some(0.0), 2);
        assert!(gpu_history_has_finite_samples(&[], &rolling));
    }

    #[test]
    fn gpu_dashboard_summary_hides_cached_values_when_disconnected() {
        let mut telemetry = TelemetrySnapshot::empty_now(0);
        telemetry.gpu_vram_used_bytes = Some(2 * 1024 * 1024 * 1024);
        telemetry.gpu_vram_total_bytes = Some(8 * 1024 * 1024 * 1024);
        assert_eq!(
            gpu_dashboard_summary(&telemetry, None, false),
            "Daemon offline"
        );

        telemetry.gpu_vram_used_bytes = None;
        telemetry.gpu_vram_total_bytes = None;
        telemetry.gpu_temp_c = Some(51.0);
        assert_eq!(dashboard_fresh_sample(telemetry.gpu_temp_c, false), None);
        assert_eq!(
            dashboard_fresh_sample(telemetry.gpu_temp_c, true),
            Some(51.0)
        );
        assert_eq!(
            gpu_dashboard_summary(&telemetry, None, false),
            "Daemon offline"
        );
        assert_eq!(
            gpu_dashboard_summary(&TelemetrySnapshot::empty_now(0), Some("Hybrid"), false),
            "Daemon offline"
        );
        assert_eq!(
            gpu_dashboard_summary(&telemetry, Some("Hybrid"), true),
            "Mode Hybrid"
        );
    }

    #[test]
    fn gpu_utilization_decode_rejects_out_of_range_and_non_finite_values() {
        for value in [-1.0, 100.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut map = HashMap::new();
            map.insert(
                dbus_keys::telemetry::GPU_USAGE_PERCENT.to_string(),
                OwnedValue::from(value),
            );
            assert_eq!(telemetry_from_dbus(map).gpu_usage_percent, None);
        }
        for value in [0.0, 100.0] {
            let mut map = HashMap::new();
            map.insert(
                dbus_keys::telemetry::GPU_USAGE_PERCENT.to_string(),
                OwnedValue::from(value),
            );
            assert_eq!(
                telemetry_from_dbus(map).gpu_usage_percent,
                Some(value as f32)
            );
        }
    }

    #[test]
    fn dashboard_cpu_package_power_preserves_zero_and_rejects_unavailable_values() {
        let mut cpu = CpuTelemetry::empty_now(0);
        assert_eq!(cpu_package_power_w(&cpu), None);
        cpu.package_power_w = Some(0.0);
        assert_eq!(cpu_package_power_w(&cpu), Some(0.0));
        cpu.package_power_w = Some(17.25);
        assert_eq!(cpu_package_power_w(&cpu), Some(17.25));
        cpu.package_power_w = Some(-0.1);
        assert_eq!(cpu_package_power_w(&cpu), None);
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            cpu.package_power_w = Some(value);
            assert_eq!(cpu_package_power_w(&cpu), None);
        }
    }

    #[test]
    #[ignore = "requires an active GTK display; run explicitly under native acceptance or Xvfb"]
    fn cpu_package_power_gtk_cards_render_fresh_states_and_recover() {
        adw::init().expect("GTK display available");

        let dashboard_page = gtk::Box::new(gtk::Orientation::Vertical, 8);
        dashboard_page.append(&gtk::Label::new(Some("Dashboard")));
        let dashboard_power = MetricCard::new("CPU Package Power");
        dashboard_page.append(dashboard_power.widget());
        let cpu_page = gtk::Box::new(gtk::Orientation::Vertical, 8);
        cpu_page.append(&gtk::Label::new(Some("CPU")));
        let cpu_power = MetricCard::new("CPU Package Power");
        cpu_page.append(cpu_power.widget());
        let pages = gtk::Box::new(gtk::Orientation::Vertical, 16);
        pages.append(&dashboard_page);
        pages.append(&cpu_page);
        let window = gtk::Window::new();
        window.set_title(Some("CPU power acceptance"));
        window.set_child(Some(&pages));
        window.present();

        let assert_state = |name: &str,
                            cpu: Option<&CpuTelemetry>,
                            connected: bool,
                            sample_now_ms: u64,
                            dashboard: (&str, Option<&str>, &str),
                            cpu_page: (&str, Option<&str>, &str)| {
            render_cpu_package_power_cards(
                &cpu_power,
                &dashboard_power,
                cpu,
                connected,
                sample_now_ms,
                true,
            );
            while glib::MainContext::default().iteration(false) {}
            assert_eq!(
                (
                    dashboard_power.displayed_value(),
                    dashboard_power.displayed_unit(),
                    dashboard_power.displayed_status(),
                ),
                (
                    dashboard.0.to_string(),
                    dashboard.1.map(str::to_string),
                    Some(dashboard.2.to_string()),
                ),
                "Dashboard state {name}"
            );
            assert_eq!(
                (
                    cpu_power.displayed_value(),
                    cpu_power.displayed_unit(),
                    cpu_power.displayed_status(),
                ),
                (
                    cpu_page.0.to_string(),
                    cpu_page.1.map(str::to_string),
                    Some(cpu_page.2.to_string()),
                ),
                "CPU page state {name}"
            );
            println!(
                "{name}: Dashboard {} {:?} [{}]; CPU page {} {:?} [{}]",
                dashboard_power.displayed_value(),
                dashboard_power.displayed_unit(),
                dashboard_power.displayed_status().unwrap_or_default(),
                cpu_power.displayed_value(),
                cpu_power.displayed_unit(),
                cpu_power.displayed_status().unwrap_or_default(),
            );
        };

        let sample_now_ms = 10_000;
        let mut sample = CpuTelemetry::empty_now(sample_now_ms);
        sample.package_power_w = Some(25.5);
        assert_state(
            "positive",
            Some(&sample),
            true,
            sample_now_ms,
            ("25.5", Some("W"), "Reporting"),
            ("25.5", Some("W"), "Reporting"),
        );
        sample.package_power_w = Some(0.0);
        assert_state(
            "genuine-zero",
            Some(&sample),
            true,
            sample_now_ms,
            ("0.0", Some("W"), "Reporting"),
            ("0.0", Some("W"), "Reporting"),
        );
        assert_state(
            "missing",
            None,
            true,
            sample_now_ms,
            ("—", None, "Unavailable"),
            ("--", None, "Unavailable"),
        );
        sample.package_power_w = Some(f32::NAN);
        assert_state(
            "invalid-non-finite",
            Some(&sample),
            true,
            sample_now_ms,
            ("—", None, "Unavailable"),
            ("--", None, "Unavailable"),
        );
        sample.package_power_w = Some(48.0);
        sample.timestamp_ms = sample_now_ms - FAN_SAMPLE_MAX_AGE_MS - 1;
        assert_state(
            "stale-connected",
            Some(&sample),
            true,
            sample_now_ms,
            ("—", None, "Unavailable"),
            ("--", None, "Unavailable"),
        );
        sample.timestamp_ms = sample_now_ms;
        assert_state(
            "disconnected-cached",
            Some(&sample),
            false,
            sample_now_ms,
            ("—", None, "Unavailable"),
            ("--", None, "Unavailable"),
        );
        sample.package_power_w = Some(7.3);
        assert_state(
            "recovery",
            Some(&sample),
            true,
            sample_now_ms,
            ("7.3", Some("W"), "Reporting"),
            ("7.3", Some("W"), "Reporting"),
        );

        window.close();
        while glib::MainContext::default().iteration(false) {}
    }

    #[test]
    fn dashboard_metric_sample_is_unavailable_during_disconnect_and_recovers() {
        assert_eq!(dashboard_fresh_sample(Some(40.0), true), Some(40.0));
        assert_eq!(dashboard_fresh_sample(Some(40.0), false), None);
        assert_eq!(dashboard_fresh_sample(Some(f32::NAN), true), None);
        assert_eq!(dashboard_fresh_sample(Some(0.0), true), Some(0.0));
    }

    #[test]
    fn history_keeps_bounded_missing_gaps_and_later_recovery_samples() {
        let mut history = vec![1.0];
        push_history(&mut history, None, 3);
        push_history(&mut history, Some(f32::NAN), 3);
        push_history(&mut history, Some(2.0), 3);
        assert_eq!(history.len(), 3);
        assert!(history[0].is_nan());
        assert!(history[1].is_nan());
        assert_eq!(history[2], 2.0);
        push_history(&mut history, None, 3);
        assert_eq!(history.len(), 3);
        assert!(history[0].is_nan());
        assert_eq!(history[1], 2.0);
        assert!(history[2].is_nan());
    }

    #[test]
    fn dashboard_missing_backend_points_to_setup_and_access() {
        let access = FeatureAvailability::new(
            FeatureAccessState::MissingBackend,
            "Install and start asusd to enable this control.",
        );

        assert_eq!(
            dashboard_control_subtitle(&access, "Apply control"),
            "Unavailable · review Setup & Access"
        );
    }

    #[test]
    fn dashboard_breakpoints_avoid_four_plus_one_packing() {
        assert_eq!(dashboard_secondary_columns(1260), 5);
        assert_eq!(dashboard_secondary_columns(1160), 5);
        assert_eq!(dashboard_secondary_columns(1159), 3);
        assert_eq!(dashboard_secondary_columns(641), 3);
        assert_eq!(dashboard_secondary_columns(640), 3);
        assert_eq!(dashboard_secondary_columns(639), 1);
        assert_eq!(dashboard_secondary_columns(780), 3);

        assert_eq!(dashboard_mode_columns(1161), 5);
        assert_eq!(dashboard_mode_columns(1160), 5);
        assert_eq!(dashboard_mode_columns(1159), 3);
        assert_eq!(dashboard_mode_columns(641), 3);
        assert_eq!(dashboard_mode_columns(640), 3);
        assert_eq!(dashboard_mode_columns(639), 1);
    }

    #[test]
    fn autostart_entry_supports_minimized_launch() {
        let settings = rog_core::UiPreferences {
            launch_on_login: true,
            start_minimized_to_tray: true,
            ..rog_core::UiPreferences::default()
        };

        let entry = autostart_desktop_entry(&settings);

        assert!(entry.contains("Type=Application"));
        assert!(entry.contains(&format!(
            "Exec=\"/usr/bin/{APP_BINARY_NAME}\" {START_MINIMIZED_ARG}"
        )));
    }

    #[test]
    fn autostart_entry_uses_quoted_absolute_paths_and_preserves_minimized_arg() {
        let executable = Path::new("/home/test user/ROG Helper/rog-helper-ui");
        let settings = rog_core::UiPreferences {
            start_minimized_to_tray: true,
            ..rog_core::UiPreferences::default()
        };

        let entry = autostart_desktop_entry_for_path(&settings, executable).unwrap();

        assert!(
            entry.contains("Exec=\"/home/test user/ROG Helper/rog-helper-ui\" --minimized-to-tray")
        );
        assert!(entry.contains("X-Rog-Helper-Autostart=true"));
        assert!(!entry.contains("TryExec="));
    }

    #[test]
    fn flatpak_autostart_uses_a_persistent_flatpak_launcher_command() {
        let settings = rog_core::UiPreferences {
            start_minimized_to_tray: true,
            ..rog_core::UiPreferences::default()
        };
        let entry =
            autostart_desktop_entry_for_flatpak(&settings, "io.github.roghelper.UI").unwrap();

        assert!(entry.contains(
            "Exec=flatpak run --command=rog-helper-ui io.github.roghelper.UI --minimized-to-tray"
        ));
        assert!(autostart_desktop_entry_for_flatpak(&settings, "invalid app id").is_err());
        assert!(autostart_desktop_entry_for_flatpak(&settings, "io.github.-roghelper").is_err());
        assert!(autostart_desktop_entry_for_flatpak(&settings, "io.github.rog;helper").is_err());
        assert!(autostart_desktop_entry_for_flatpak(&settings, "io.github.rog\nhelper").is_err());
    }

    #[test]
    fn autostart_status_reports_stale_entries_and_respects_disabled_entries() {
        let entry = autostart_desktop_entry(&rog_core::UiPreferences::default());
        let expected_exec = entry
            .lines()
            .find(|line| line.starts_with("Exec="))
            .unwrap();

        let missing_target = autostart_status_for_entry(&entry, expected_exec, false);
        assert!(!missing_target.enabled);
        assert!(missing_target.message.unwrap().contains("stale"));

        let mismatched_exec = autostart_status_for_entry(&entry, "Exec=other", true);
        assert!(!mismatched_exec.enabled);
        assert!(mismatched_exec.message.unwrap().contains("stale"));

        let disabled = entry.replace("X-GNOME-Autostart-enabled=true", "Hidden=true");
        let disabled_status = autostart_status_for_entry(&disabled, expected_exec, true);
        assert!(!disabled_status.enabled);
        assert_eq!(disabled_status.message, None);

        let stale_and_disabled = disabled.replace(expected_exec, "Exec=other");
        let status = autostart_status_for_entry(&stale_and_disabled, expected_exec, true);
        assert!(!status.enabled);
        assert!(status.message.unwrap().contains("stale"));
    }

    #[test]
    fn autostart_exec_arg_escapes_desktop_entry_metacharacters() {
        assert_eq!(
            desktop_entry_exec_arg(Path::new("/tmp/ROG $Helper/\"ui\"")).unwrap(),
            r#""/tmp/ROG \$Helper/\"ui\"""#
        );
        assert!(desktop_entry_exec_arg(Path::new("relative/path")).is_err());
    }

    #[test]
    fn autostart_writer_preserves_unrelated_entries_and_removes_only_owned_entries() {
        let directory = std::env::temp_dir().join(format!(
            "rog-helper-autostart-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(AUTOSTART_DESKTOP_FILE_NAME);
        let unrelated = "[Desktop Entry]\nName=Other\nExec=other-app\n";
        std::fs::write(&path, unrelated).unwrap();

        assert!(sync_autostart_entry(&path, true, Some("replacement")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), unrelated);

        let similar_user_entry = legacy_autostart_desktop_entry(false)
            .replace("Control ASUS ROG", "Custom control ASUS ROG");
        std::fs::write(&path, &similar_user_entry).unwrap();
        assert!(sync_autostart_entry(&path, false, None).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), similar_user_entry);

        let owned = autostart_desktop_entry(&rog_core::UiPreferences::default());
        std::fs::write(&path, &owned).unwrap();
        sync_autostart_entry(&path, false, None).unwrap();
        assert!(!path.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn editable_draft_poll_never_overwrites_dirty_battery_selection() {
        let mut edit = EditableDraft::default();
        edit.update_reported(Some(80_u8));
        edit.set_user_draft(60);
        edit.update_reported(Some(80));

        assert_eq!(edit.reported, Some(80));
        assert_eq!(edit.draft, Some(60));
        assert!(edit.is_dirty());
    }

    #[test]
    fn editable_draft_survives_focus_loss_equivalent_and_apply_uses_draft() {
        let mut edit = EditableDraft::default();
        edit.update_reported(Some(80_u8));
        edit.set_user_draft(60);

        // Focus is deliberately not an input to the state machine.
        assert_eq!(edit.begin_apply(), Some(60));
        assert_eq!(edit.draft, Some(60));
        assert_eq!(edit.applying, Some(60));
    }

    #[test]
    fn editable_draft_failed_apply_preserves_selection_for_retry() {
        let mut edit = EditableDraft::default();
        edit.update_reported(Some(80_u8));
        edit.set_user_draft(60);
        let _ = edit.begin_apply();
        edit.apply_failed();

        assert_eq!(edit.reported, Some(80));
        assert_eq!(edit.draft, Some(60));
        assert!(edit.is_dirty());
        assert_eq!(edit.begin_apply(), Some(60));
    }

    #[test]
    fn editable_draft_waits_for_matching_report_before_committing_apply() {
        let mut edit = EditableDraft::default();
        edit.update_reported(Some(80_u8));
        edit.set_user_draft(60);
        assert_eq!(edit.begin_apply(), Some(60));
        edit.update_reported(Some(80));
        assert_eq!(edit.draft, Some(60));
        assert_eq!(edit.applying, Some(60));

        edit.update_reported(Some(60));
        assert_eq!(edit.reported, Some(60));
        assert_eq!(edit.draft, Some(60));
        assert!(!edit.is_dirty());
        assert_eq!(edit.applying, None);
    }

    #[test]
    fn fan_sync_draft_survives_stale_poll_while_apply_is_pending() {
        let mut sync = EditableDraft::default();
        sync.update_reported(Some(false));
        sync.set_user_draft(true);
        assert_eq!(sync.begin_apply(), Some(true));

        sync.update_reported(Some(false));
        assert_eq!(sync.draft, Some(true));
        assert_eq!(sync.applying, Some(true));

        sync.update_reported(Some(true));
        assert_eq!(sync.draft, Some(true));
        assert_eq!(sync.applying, None);
    }

    #[test]
    fn editable_draft_reset_discards_pending_change() {
        let mut edit = EditableDraft::default();
        edit.update_reported(Some(80_u8));
        edit.set_user_draft(60);
        edit.reset();
        assert_eq!(edit.draft, Some(80));
        assert!(!edit.is_dirty());
    }

    #[test]
    fn keyboard_brightness_draft_has_the_same_poll_protection() {
        let mut edit = EditableDraft::default();
        edit.update_reported(Some(3_u64));
        edit.set_user_draft(1);
        edit.update_reported(Some(3));
        assert_eq!(edit.draft, Some(1));
        assert!(edit.is_dirty());
    }

    #[test]
    fn cpu_quick_control_drafts_survive_poll_after_focus_loss() {
        let mut turbo = EditableDraft::default();
        let mut preset = EditableDraft::default();
        let mut limits = EditableDraft::default();
        turbo.update_reported(Some(true));
        preset.update_reported(Some("Balanced".to_string()));
        limits.update_reported(Some((Some(800_u32), Some(4200_u32))));

        turbo.set_user_draft(false);
        preset.set_user_draft("Performance".to_string());
        limits.set_user_draft((Some(1200), Some(3600)));

        turbo.update_reported(Some(true));
        preset.update_reported(Some("Balanced".to_string()));
        limits.update_reported(Some((Some(800), Some(4200))));

        assert_eq!(turbo.draft, Some(false));
        assert_eq!(preset.draft.as_deref(), Some("Performance"));
        assert_eq!(limits.draft, Some((Some(1200), Some(3600))));
    }

    #[test]
    fn cpu_policy_and_gpu_page_drafts_survive_poll_after_focus_loss() {
        let mut governor = EditableDraft::default();
        let mut epp = EditableDraft::default();
        let mut profile = EditableDraft::default();
        let mut gpu_mode = EditableDraft::default();
        governor.update_reported(Some("powersave".to_string()));
        epp.update_reported(Some("balance_power".to_string()));
        profile.update_reported(Some("Balanced".to_string()));
        gpu_mode.update_reported(Some("Hybrid".to_string()));

        governor.set_user_draft("performance".to_string());
        epp.set_user_draft("performance".to_string());
        profile.set_user_draft("Turbo".to_string());
        gpu_mode.set_user_draft("Integrated".to_string());

        governor.update_reported(Some("powersave".to_string()));
        epp.update_reported(Some("balance_power".to_string()));
        profile.update_reported(Some("Balanced".to_string()));
        gpu_mode.update_reported(Some("Hybrid".to_string()));

        assert_eq!(governor.begin_apply().as_deref(), Some("performance"));
        assert_eq!(epp.begin_apply().as_deref(), Some("performance"));
        assert_eq!(profile.begin_apply().as_deref(), Some("Turbo"));
        assert_eq!(gpu_mode.begin_apply().as_deref(), Some("Integrated"));
    }

    #[test]
    fn clean_programmatic_sync_does_not_create_a_draft() {
        let mut edit = EditableDraft::default();
        edit.update_reported(Some(80_u8));
        edit.update_reported(Some(80));
        assert_eq!(edit.draft, Some(80));
        assert!(!edit.is_dirty());
    }

    #[tokio::test]
    async fn display_failure_discovery_runs_before_shared_state_lock() {
        let shared = Arc::new(Mutex::new(SharedUiState::default()));
        shared.lock().unwrap().display_action_in_progress = true;
        let probe = shared.clone();
        let lock_was_available = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = lock_was_available.clone();
        let snapshot = display::DisplaySnapshot {
            session_type: "x11".into(),
            backend: "XRandR".into(),
            internal_output: None,
            current_mode: None,
            current_rate: None,
            supported_rates: Vec::new(),
            reason: "discovery fixture".into(),
        };

        complete_display_apply(shared.clone(), Err("xrandr timed out".into()), move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            observed.store(
                probe.try_lock().is_ok(),
                std::sync::atomic::Ordering::SeqCst,
            );
            snapshot
        })
        .await;

        assert!(lock_was_available.load(std::sync::atomic::Ordering::SeqCst));
        let state = shared.lock().unwrap();
        assert!(!state.display_action_in_progress);
        assert_eq!(state.display_snapshot.reason, "xrandr timed out");
    }
}
