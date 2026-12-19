use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Context;
use clap::{Parser, Subcommand};
use regex::Regex;
use rog_core::{
    dbus_keys, native_aura_readiness_reason, DeviceCaps, FanCaps, FanInfo, FeatureAccessState,
    FeatureAvailability, LightingBackendKind, LightingDiagnostics, LightingMode, LightingSpeed,
    PRIVILEGED_API_VERSION, PRIVILEGED_DBUS_INTERFACE, PRIVILEGED_DBUS_NAME, PRIVILEGED_DBUS_PATH,
};
use rog_providers::asusd::AsusdPlatformProvider;
use rog_providers::aura::{AuraProbeDiagnostics, AuraProvider};
use rog_providers::aura_hid::{
    g615jm_lighting_caps, scan_native_aura_hid, G615JM_PHYSICAL_VALIDATION_RECORDED,
};
use rog_providers::cpu::CpuTelemetryProvider;
use rog_providers::dbus;
use rog_providers::hwmon::HwmonTelemetryProvider;
use rog_providers::kbd_backlight::KbdBacklightSysfs;
use rog_providers::lighting::build_lighting_diagnostics;
use rog_providers::nvidia_smi::{NvidiaSmiProbe, NvidiaSmiTelemetryProvider};
use rog_providers::power_supply::PowerSupplySysfsProvider;
use rog_providers::setup::{probe_setup_status, RogHelperdProbe};
use rog_providers::supergfx::SupergfxProvider;
use rog_providers::traits::{BatteryProvider, GpuProvider, ProfileProvider};
use tracing::{info, warn};

mod issue_report;

#[derive(Debug, Parser)]
#[command(
    name = "rog-helper",
    version,
    about = "rog-helper diagnostics + probing tool"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Debug, Subcommand)]
enum ProfileCmd {
    /// Cycle through the profile choices currently advertised by asusd.
    Cycle,
}

#[derive(Debug, Subcommand)]
enum LightingCmd {
    /// Adjust keyboard brightness through rog-helperd.
    Brightness { action: BrightnessAction },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum BrightnessAction {
    Up,
    Down,
    Toggle,
}

#[derive(Debug, Subcommand)]
enum AutomationCmd {
    /// Pause policy application until explicitly resumed.
    Pause,
    /// Resume policy evaluation.
    Resume,
}

#[derive(Debug, Subcommand)]
enum StorageCmd {
    /// List physical drives and mounted volume usage.
    List,
    /// Show current read/write activity.
    Status,
    /// Query available read-only SMART health data.
    Health,
    /// Show detailed read-only diagnostics.
    Diagnostics,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Inspect physical storage through the shared storage provider.
    Storage {
        #[command(subcommand)]
        command: Option<StorageCmd>,
    },
    /// Check service readiness, hardware access, and write permissions.
    SetupCheck,
    /// Print presence of key services (DBus + systemd).
    Services,
    /// List and optionally introspect system DBus services.
    Dbus {
        /// Regex used to filter bus names (case-insensitive).
        #[arg(
            long,
            default_value = "asus|rog|aura|kbd|keyboard|led|rgb|supergfx|power|upower"
        )]
        filter: String,
        /// Introspect a specific service name.
        #[arg(long)]
        service: Option<String>,
        /// Object path to introspect (defaults to "/").
        #[arg(long, default_value = "/")]
        path: String,
        /// If set, walk the introspection tree up to this depth.
        #[arg(long)]
        depth: Option<usize>,
        /// Maximum number of nodes to introspect when walking.
        #[arg(long, default_value_t = 50)]
        max_nodes: usize,
        /// Introspection call timeout in milliseconds.
        #[arg(long, default_value_t = 1500)]
        timeout_ms: u64,
    },
    /// Print detected hwmon sensors and a one-shot telemetry snapshot.
    Sensors {
        /// Override hwmon root (default: /sys/class/hwmon).
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Print a best-effort DeviceCaps summary (Milestone 1).
    Caps,
    /// Print detected fan telemetry and control support.
    Fans,
    /// Print fan capability summary only.
    FanCaps,
    /// Print keyboard lighting and RGB/Aura diagnostics, or adjust brightness.
    Lighting {
        #[command(subcommand)]
        command: Option<LightingCmd>,
    },
    /// Print keyboard lighting and RGB/Aura diagnostics only.
    LightingDiagnostics,
    /// Supervised, exact-target Aura physical-validation preparation/sequence.
    LightingTest {
        /// Print and, only with the exact confirmation flag, run the fixed safe sequence.
        #[arg(long)]
        safe_sequence: bool,
        /// Confirm a supervised physical write to the exact G615JMR target.
        #[arg(long)]
        confirm_g615jmr_physical_write: bool,
    },
    /// Print a read-only Markdown record for hardware validation.
    HardwareReport,
    /// Print a bounded, redacted report from daemon-collected thermal telemetry.
    ThermalReport {
        /// Emit structured JSON instead of human-readable text.
        #[arg(long)]
        json: bool,
    },
    /// Print a redacted, read-only Markdown issue report for copying into an issue.
    IssueReport,
    /// Report optional privileged-helper and PolicyKit availability through rog-helperd.
    PrivilegedStatus,
    /// Semantic profile actions routed through rog-helperd.
    Profile {
        #[command(subcommand)]
        command: ProfileCmd,
    },
    /// Pause or resume automatic policy through rog-helperd.
    Automation {
        #[command(subcommand)]
        command: AutomationCmd,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,rog_helper=debug".into()),
        )
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();

    let cli = Cli::parse();

    match cli.cmd {
        Cmd::Storage { command } => cmd_storage(command).await,
        Cmd::SetupCheck => cmd_setup_check().await?,
        Cmd::Services => cmd_services().await?,
        Cmd::Dbus {
            filter,
            service,
            path,
            depth,
            max_nodes,
            timeout_ms,
        } => {
            cmd_dbus(
                &filter,
                service.as_deref(),
                &path,
                depth,
                max_nodes,
                timeout_ms,
            )
            .await?
        }
        Cmd::Sensors { root } => cmd_sensors(root.as_deref()).await?,
        Cmd::Caps => cmd_caps().await?,
        Cmd::Fans => cmd_fans().await?,
        Cmd::FanCaps => cmd_fan_caps().await?,
        Cmd::Lighting { command } => match command {
            Some(LightingCmd::Brightness { action }) => cmd_lighting_brightness(action).await?,
            None => cmd_lighting_diagnostics().await?,
        },
        Cmd::LightingDiagnostics => cmd_lighting_diagnostics().await?,
        Cmd::LightingTest {
            safe_sequence,
            confirm_g615jmr_physical_write,
        } => cmd_lighting_test(safe_sequence, confirm_g615jmr_physical_write).await?,
        Cmd::HardwareReport => cmd_hardware_report().await?,
        Cmd::ThermalReport { json } => cmd_thermal_report(json).await?,
        Cmd::IssueReport => issue_report::print().await?,
        Cmd::PrivilegedStatus => cmd_privileged_status().await?,
        Cmd::Profile {
            command: ProfileCmd::Cycle,
        } => cmd_profile_cycle().await?,
        Cmd::Automation { command } => match command {
            AutomationCmd::Pause => cmd_automation_pause().await?,
            AutomationCmd::Resume => cmd_automation_resume().await?,
        },
    }

    Ok(())
}

async fn cmd_storage(command: Option<StorageCmd>) {
    let mut provider = rog_providers::storage::StorageProvider::new();
    let mut state = provider.sample();
    if matches!(&command, Some(StorageCmd::Status)) {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        state = provider.sample();
    }
    println!(
        "Storage: {} ({} physical drives)",
        state.status,
        state.drives.len()
    );
    for drive in &state.drives {
        println!(
            "\n{} — {} ({}, {}, {} bytes)",
            drive.name, drive.model, drive.kind, drive.transport, drive.capacity_bytes
        );
        match &command {
            Some(StorageCmd::Status) => {
                if let Some(io) = &drive.io {
                    println!(
                        "  read {} B/s, write {} B/s, {} read IOPS, {} write IOPS",
                        io.read_bytes_per_sec, io.write_bytes_per_sec, io.read_iops, io.write_iops
                    );
                } else {
                    println!("  live I/O: awaiting second sample");
                }
            }
            Some(StorageCmd::Health | StorageCmd::Diagnostics) => {
                let cached = rog_providers::storage_health::read_cached_udisks_health(drive).await;
                let health = if drive.rotational {
                    cached.unwrap_or_else(|| rog_core::StorageHealth {
                        state: "unknown".into(),
                        reason: "No cached SMART result; idle drive was not awakened".into(),
                        ..Default::default()
                    })
                } else {
                    let direct = rog_providers::storage_health::read_health(drive);
                    if matches!(
                        direct.state.as_str(),
                        "unknown" | "unsupported" | "permission_denied"
                    ) {
                        cached.unwrap_or(direct)
                    } else {
                        direct
                    }
                };
                println!(
                    "  health: {} — {} [{}]",
                    health.state, health.reason, health.source
                );
                if matches!(command, Some(StorageCmd::Diagnostics)) {
                    for attribute in health.attributes {
                        println!(
                            "    {}: {} {}",
                            attribute.key,
                            attribute.value,
                            attribute.unit.unwrap_or_default()
                        );
                    }
                }
            }
            _ => {
                for volume in &drive.volumes {
                    println!(
                        "  volume {}: {} bytes, {}",
                        volume.name, volume.size_bytes, volume.status
                    );
                    if let (Some(used), Some(available)) =
                        (volume.used_bytes, volume.available_bytes)
                    {
                        println!("    used {} bytes, available {} bytes", used, available);
                    }
                }
                for temperature in &drive.temperatures {
                    println!(
                        "  {}: {:.1} °C [{}]",
                        temperature.label, temperature.celsius, temperature.source
                    );
                }
            }
        }
    }
}

async fn cmd_privileged_status() -> anyhow::Result<()> {
    use dbus_keys::privileged_status as keys;
    use zbus::zvariant::OwnedValue;

    let mut daemon_info = HashMap::new();
    let status: Option<HashMap<String, OwnedValue>> = match zbus::Connection::session().await {
        Ok(connection) => match zbus::Proxy::new(
            &connection,
            "io.github.roghelper.Daemon",
            "/io/github/roghelper/Daemon",
            "io.github.roghelper.Daemon1",
        )
        .await
        {
            Ok(proxy) => {
                daemon_info = proxy.call("GetDaemonInfo", &()).await.unwrap_or_default();
                proxy.call("GetPrivilegedStatus", &()).await.ok()
            }
            Err(_) => None,
        },
        Err(_) => None,
    };
    let status = status.unwrap_or_default();
    let install = probe_privileged_installation(Path::new("/"), Path::new("/dev"));
    let daemon_reachable = !status.is_empty();
    let daemon_api = map_u64(&daemon_info, dbus_keys::daemon_info::API_VERSION);
    let daemon_version = map_string(&daemon_info, dbus_keys::daemon_info::PACKAGE_VERSION);
    let daemon_compatible = daemon_api == Some(u64::from(dbus_keys::DAEMON_API_VERSION))
        && daemon_version.as_deref() == Some(env!("CARGO_PKG_VERSION"));
    let helper_reachable = map_bool(&status, keys::HELPER_REACHABLE).unwrap_or(false);
    let helper_compatible = map_bool(&status, keys::HELPER_COMPATIBLE).unwrap_or(false);
    let polkit_available = map_bool(&status, keys::POLKIT_AVAILABLE).unwrap_or(false);
    let categories = status
        .get(keys::CATEGORIES_AVAILABLE)
        .cloned()
        .and_then(|value| Vec::<String>::try_from(value).ok())
        .unwrap_or_default();

    println!("ROG Helper Installation Status");
    println!("==============================");
    println!();
    println!("Application");
    println!("-----------");
    println!("UI binary: {}", installed_word(install.ui_binary_installed));
    println!(
        "daemon binary: {}",
        installed_word(install.daemon_binary_installed)
    );
    println!("CLI: {}", installed_word(install.cli_binary_installed));
    println!();
    println!("Session service");
    println!("---------------");
    println!(
        "DBus activation: {}",
        installed_word(install.session_dbus_activation_installed)
    );
    println!(
        "systemd user unit: {}",
        installed_word(install.user_systemd_unit_installed)
    );
    println!("daemon reachable: {}", yes_no(daemon_reachable));
    println!(
        "API: {}",
        if daemon_compatible {
            "compatible"
        } else if daemon_reachable {
            "incompatible (restart the user service after upgrading)"
        } else {
            "unavailable"
        }
    );
    println!(
        "daemon package version: {}",
        daemon_version.as_deref().unwrap_or("unavailable")
    );
    println!();

    println!("Privileged integration");
    println!("-----------------------");
    println!("binary_installed: {}", install.binary_installed);
    println!("systemd_unit_installed: {}", install.systemd_unit_installed);
    println!(
        "dbus_activation_installed: {}",
        install.dbus_activation_installed
    );
    println!("dbus_policy_installed: {}", install.dbus_policy_installed);
    println!(
        "polkit_policy_installed: {}",
        install.polkit_policy_installed
    );
    println!("service_reachable: {}", helper_reachable);
    println!("api_compatible: {}", helper_compatible);
    println!();
    println!("Aura");
    println!("----");
    println!("udev_rule_installed: {}", install.udev_rule_installed);
    println!("device_detected: {}", install.device_detected);
    println!("symlink: /dev/rog-helper-aura");
    println!("symlink_valid: {}", install.symlink_valid);
    println!("descriptor_verified: {}", install.descriptor_verified);
    println!(
        "RGB control path: {}",
        if install.device_detected
            && install.symlink_valid
            && install.descriptor_verified
            && helper_compatible
            && categories.iter().any(|category| category == "lighting")
        {
            "ready"
        } else if install.device_detected {
            "not ready"
        } else {
            "not applicable (supported hardware not detected)"
        }
    );
    println!(
        "protocol: {}",
        install.protocol.as_deref().unwrap_or("unavailable")
    );
    println!();
    println!("Daemon capability status");
    println!("------------------------");
    print_bool_status(&status, keys::HELPER_INSTALLED, "helper installed");
    print_bool_status(&status, keys::HELPER_REACHABLE, "helper reachable");
    print_bool_status(&status, keys::HELPER_COMPATIBLE, "helper compatible");
    println!(
        "  helper version: {}",
        map_string(&status, keys::HELPER_VERSION)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "unavailable".to_string())
    );
    print_bool_status(&status, keys::POLKIT_AVAILABLE, "authorization available");
    println!(
        "  authorization backend: {}",
        map_string(&status, keys::AUTHORIZATION_BACKEND)
            .unwrap_or_else(|| "unavailable".to_string())
    );
    println!(
        "  authorization state: {}",
        map_string(&status, keys::AUTHORIZATION_STATE).unwrap_or_else(|| "unavailable".to_string())
    );
    println!(
        "  privileged categories available: {}",
        if categories.is_empty() {
            "none".to_string()
        } else {
            categories.join(", ")
        }
    );
    println!();
    println!("Optional providers");
    println!("------------------");
    println!("asusd: {}", optional_provider_status(&["asusd", "asusctl"]));
    println!(
        "supergfxd: {}",
        optional_provider_status(&["supergfxd", "supergfxctl"])
    );
    println!();
    println!("Overall");
    println!("-------");
    let application_ready = install.ui_binary_installed
        && install.daemon_binary_installed
        && install.cli_binary_installed;
    let session_ready = install.session_dbus_activation_installed
        && install.user_systemd_unit_installed
        && daemon_reachable
        && daemon_compatible;
    let privileged_ready = install.binary_installed
        && install.systemd_unit_installed
        && install.dbus_activation_installed
        && install.dbus_policy_installed
        && install.polkit_policy_installed
        && install.udev_rule_installed
        && helper_reachable
        && helper_compatible
        && polkit_available;
    let aura_ready = !install.device_detected
        || (install.symlink_valid
            && install.descriptor_verified
            && categories.iter().any(|category| category == "lighting"));
    let ready = application_ready && session_ready && privileged_ready && aura_ready;
    println!("{}", if ready { "READY" } else { "NEEDS ATTENTION" });
    if !ready {
        anyhow::bail!("ROG Helper installation is not ready; review the failed checks above");
    }
    Ok(())
}

async fn daemon_connection() -> anyhow::Result<zbus::Connection> {
    zbus::Connection::session()
        .await
        .context("could not connect to the session bus")
}

async fn daemon_proxy(connection: &zbus::Connection) -> anyhow::Result<zbus::Proxy<'_>> {
    let proxy = zbus::Proxy::new(
        connection,
        "io.github.roghelper.Daemon",
        "/io/github/roghelper/Daemon",
        "io.github.roghelper.Daemon1",
    )
    .await
    .context("could not create a rog-helperd client")?;
    let _: HashMap<String, zbus::zvariant::OwnedValue> = proxy
        .call("GetDaemonInfo", &())
        .await
        .context("rog-helperd is unavailable; start the ROG Helper session service first")?;
    Ok(proxy)
}

async fn cmd_thermal_report(json: bool) -> anyhow::Result<()> {
    let connection = daemon_connection().await?;
    let proxy = daemon_proxy(&connection).await?;
    let telemetry: HashMap<String, zbus::zvariant::OwnedValue> = proxy
        .call("GetTelemetry", &())
        .await
        .context("could not read daemon thermal telemetry")?;
    let fan_state: HashMap<String, zbus::zvariant::OwnedValue> =
        proxy.call("GetFanState", &()).await.unwrap_or_default();
    let mut report = thermal_report_from_dbus(&telemetry);
    thermal_report_add_fan_state(&mut report, &fan_state);
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("Thermal report (daemon-collected, read-only)");
        for component in ["cpu", "gpu"] {
            let reading = report["primary"][component]["temperature_c"]
                .as_f64()
                .map(|value| format!("{value:.1} °C"))
                .unwrap_or_else(|| "Unavailable".into());
            println!("{} temperature: {reading}", component.to_ascii_uppercase());
            println!(
                "{} thermal-throttling status: unavailable (no supported driver-reported flag or counter)",
                component.to_ascii_uppercase()
            );
        }
        if let Some(sensors) = report["sensors"].as_array() {
            for sensor in sensors {
                println!(
                    "{}: {} · {} · provider {} · identity {}",
                    terminal_safe(sensor["label"].as_str().unwrap_or("Thermal sensor")),
                    terminal_safe(sensor["reading"].as_str().unwrap_or("unavailable")),
                    terminal_safe(sensor["availability"].as_str().unwrap_or("unknown")),
                    terminal_safe(sensor["provider"].as_str().unwrap_or("unknown")),
                    sensor["identity_confidence"].as_str().unwrap_or("unknown")
                );
            }
        }
        if let Some(histories) = report["history"].as_array() {
            for history in histories {
                println!(
                    "History {} [{}]: session min {} · max {} · avg {} · {} samples · {} unavailable",
                    terminal_safe(history["sensor"].as_str().unwrap_or("Thermal sensor")),
                    terminal_safe(history["unit"].as_str().unwrap_or("unknown")),
                    history["minimum"].as_f64().map(|value| format!("{value:.1}")).unwrap_or_else(|| "—".into()),
                    history["maximum"].as_f64().map(|value| format!("{value:.1}")).unwrap_or_else(|| "—".into()),
                    history["average"].as_f64().map(|value| format!("{value:.1}")).unwrap_or_else(|| "—".into()),
                    history["sample_count"].as_u64().unwrap_or_default(),
                    history["unavailable_count"].as_u64().unwrap_or_default(),
                );
                if let Some(windows) = history["windows"].as_array() {
                    for window in windows {
                        println!(
                            "  {}s window: min {} · max {} · avg {} · {} samples · {} unavailable",
                            window["range_seconds"].as_u64().unwrap_or_default(),
                            window["minimum"]
                                .as_f64()
                                .map(|value| format!("{value:.1}"))
                                .unwrap_or_else(|| "—".into()),
                            window["maximum"]
                                .as_f64()
                                .map(|value| format!("{value:.1}"))
                                .unwrap_or_else(|| "—".into()),
                            window["average"]
                                .as_f64()
                                .map(|value| format!("{value:.1}"))
                                .unwrap_or_else(|| "—".into()),
                            window["sample_count"].as_u64().unwrap_or_default(),
                            window["unavailable_count"].as_u64().unwrap_or_default(),
                        );
                    }
                }
            }
        }
        if let Some(fans) = report["fans"].as_array() {
            for fan in fans {
                println!(
                    "{} RPM: {} · {} · source sample age unknown",
                    terminal_safe(fan["label"].as_str().unwrap_or("Fan endpoint")),
                    fan["rpm"]
                        .as_u64()
                        .map(|rpm| rpm.to_string())
                        .unwrap_or_else(|| "Unavailable".into()),
                    terminal_safe(fan["availability"].as_str().unwrap_or("unknown"))
                );
            }
        }
        if let Some(mode) = report["cooling"]["control_access_mode"].as_str() {
            println!(
                "Cooling control access: {} (firmware state unconfirmed)",
                terminal_safe(mode)
            );
        }
        if let Some(fans) = report["cooling"]["recognized_fans"].as_array() {
            for fan in fans {
                println!(
                    "{} driver-reported mode: {} (firmware state unconfirmed)",
                    terminal_safe(fan["label"].as_str().unwrap_or("Fan")),
                    terminal_safe(
                        fan["driver_reported_mode"]
                            .as_str()
                            .unwrap_or("unavailable")
                    )
                );
            }
        }
        if let Some(guardian) = report["cooling"]["guardian"].as_object() {
            println!(
                "Thermal guardian: {} · recovery {}",
                guardian
                    .get("state")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown"),
                guardian
                    .get("recovery_armed")
                    .and_then(serde_json::Value::as_bool)
                    .map(|armed| if armed { "armed" } else { "unarmed" })
                    .unwrap_or("unknown")
            );
        }
        if let Some(events) = report["events"].as_array() {
            for event in events {
                println!(
                    "{}: {} ({})",
                    terminal_safe(event["severity"].as_str().unwrap_or("notice")),
                    terminal_safe(event["explanation"].as_str().unwrap_or("Thermal event")),
                    terminal_safe(event["evidence"].as_str().unwrap_or("no evidence"))
                );
            }
            if events.is_empty() {
                println!("No advisory diagnostic events recorded.");
            }
        }
        println!("Hardware sample age is unknown when the provider does not supply it.");
    }
    Ok(())
}

fn terminal_safe(value: &str) -> String {
    value
        .chars()
        .take(256)
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

fn thermal_report_from_dbus(
    telemetry: &HashMap<String, zbus::zvariant::OwnedValue>,
) -> serde_json::Value {
    use zbus::zvariant::OwnedValue;

    fn rows(
        map: &HashMap<String, OwnedValue>,
        key: &str,
        limit: usize,
    ) -> Vec<HashMap<String, OwnedValue>> {
        let Some(array) = map
            .get(key)
            .and_then(|value| <&zbus::zvariant::Array>::try_from(value).ok())
        else {
            return Vec::new();
        };
        array
            .iter()
            .take(limit)
            .filter_map(|value| {
                OwnedValue::try_from(value.clone())
                    .ok()
                    .and_then(|value| HashMap::try_from(value).ok())
            })
            .collect()
    }
    fn text(map: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
        map.get(key)
            .and_then(|value| <&str>::try_from(value).ok())
            .map(|value| {
                if value.starts_with('/') || value.contains("/sys/") {
                    "redacted hardware path".into()
                } else {
                    value
                        .chars()
                        .take(256)
                        .map(|character| {
                            if character.is_control() {
                                ' '
                            } else {
                                character
                            }
                        })
                        .collect()
                }
            })
    }
    fn number(map: &HashMap<String, OwnedValue>, key: &str) -> Option<f64> {
        map.get(key)
            .and_then(|value| f64::try_from(value).ok())
            .filter(|value| value.is_finite())
    }
    fn integer(map: &HashMap<String, OwnedValue>, key: &str) -> Option<u64> {
        map.get(key).and_then(|value| {
            u64::try_from(value)
                .ok()
                .or_else(|| u32::try_from(value).ok().map(u64::from))
        })
    }
    fn boolean(map: &HashMap<String, OwnedValue>, key: &str) -> bool {
        map.get(key)
            .and_then(|value| bool::try_from(value).ok())
            .unwrap_or(false)
    }

    let sensors = rows(telemetry, dbus_keys::TELEMETRY_THERMAL_SENSORS_KEY, 128)
        .into_iter()
        .map(|row| {
            let value = number(&row, "value");
            let unit = text(&row, "unit").unwrap_or_default();
            let label = text(&row, "original_label").unwrap_or_else(|| "Thermal sensor".into());
            serde_json::json!({
                "label": if label.starts_with('/') || label.contains("/sys/") { "Thermal sensor".into() } else { label },
                "component": text(&row, "component").unwrap_or_else(|| "unknown".into()),
                "provider": text(&row, "provider").unwrap_or_else(|| "unknown".into()),
                "reading": value.map(|value| format!("{value:.1} {unit}")).unwrap_or_else(|| "Unavailable".into()),
                "value": value,
                "unit": unit,
                "availability": text(&row, "availability").unwrap_or_else(|| "unknown".into()),
                "identity_confidence": text(&row, "identity_confidence").unwrap_or_else(|| "unknown".into()),
                "collected_at_ms": integer(&row, "collected_at_ms"),
                "collection_age_ms": integer(telemetry, "timestamp_ms").zip(integer(&row, "collected_at_ms")).map(|(now, sampled)| now.saturating_sub(sampled)),
                "last_successful_at_ms": integer(&row, "last_successful_at_ms"),
                "hardware_sample_age_ms": integer(&row, "hardware_sample_age_ms"),
                "diagnostic_reason": text(&row, "diagnostic_reason"),
            })
        })
        .collect::<Vec<_>>();

    let primary = [
        ("cpu", dbus_keys::telemetry::CPU_TEMP_C, "timestamp_ms"),
        (
            "gpu",
            dbus_keys::telemetry::GPU_TEMP_C,
            dbus_keys::telemetry::GPU_TEMP_COLLECTED_AT_MS,
        ),
    ]
    .into_iter()
    .map(|(component, key, timestamp_key)| {
        let temperature = telemetry
            .get(key)
            .and_then(|value| f64::try_from(value).ok())
            .filter(|value| value.is_finite());
        (
            component.to_string(),
            serde_json::json!({
                "temperature_c": temperature,
                "availability": if temperature.is_some() { "available" } else { "unavailable_or_unsupported" },
                "thermal_throttling_status": "unavailable",
                "thermal_throttling_reason": "No supported driver-reported throttle flag or counter is available.",
                "collection_timestamp_ms": integer(telemetry, timestamp_key),
                "hardware_sample_age": "unknown",
            }),
        )
    })
    .collect::<serde_json::Map<_, _>>();

    let histories = rows(telemetry, dbus_keys::TELEMETRY_THERMAL_HISTORY_KEY, 8)
        .into_iter()
        .filter_map(|row| {
            let sensor_id = text(&row, "sensor_id")?;
            let metric = match text(&row, "metric").as_deref() {
                None | Some("temperature_celsius") => "temperature_celsius",
                Some("fan_rpm") => "fan_rpm",
                _ => "unknown",
            };
            let unit = if metric == "fan_rpm" { "RPM" } else { "°C" };
            let label = match sensor_id.as_str() {
                "cpu.package" => "CPU package",
                "gpu.core" => "GPU core",
                "fan.rpm.asus-wmi:cpu" => "CPU fan",
                "fan.rpm.asus-wmi:gpu" => "GPU fan",
                "fan.rpm.asus-wmi:mid" => "Mid fan",
                _ => "Additional thermal sensor",
            };
            let windows = rows(&row, "windows", 4)
                .into_iter()
                .map(|window| {
                    let points = rows(&window, "points", 60)
                        .into_iter()
                        .map(|point| serde_json::json!({
                            "timestamp_boottime_ms": integer(&point, "timestamp_ms"),
                            "value": number(&point, "value"),
                            "break_before": point.get("break_before").and_then(|value| bool::try_from(value).ok()).unwrap_or(false),
                        }))
                        .collect::<Vec<_>>();
                    serde_json::json!({
                        "range_seconds": integer(&window, "range_seconds"),
                        "minimum": number(&window, "minimum"),
                        "maximum": number(&window, "maximum"),
                        "average": number(&window, "average"),
                        "sample_count": integer(&window, "sample_count"),
                        "unavailable_count": integer(&window, "unavailable_count"),
                        "points": points,
                    })
                })
                .collect::<Vec<_>>();
            Some(serde_json::json!({
                "sensor": label,
                "metric": metric,
                "unit": unit,
                "minimum": number(&row, "minimum"),
                "maximum": number(&row, "maximum"),
                "average": number(&row, "average"),
                "sample_count": integer(&row, "sample_count"),
                "unavailable_count": integer(&row, "unavailable_count"),
                "statistics_scope": "bounded daemon session history",
                "windows": windows,
            }))
        })
        .collect::<Vec<_>>();

    let fans = rows(telemetry, dbus_keys::TELEMETRY_FAN_ROWS_KEY, 128)
        .into_iter()
        .map(|row| {
            let rpm = integer(&row, "rpm");
            let freshness = text(&row, "freshness").unwrap_or_else(|| "unknown".into());
            let available = boolean(&row, "telemetry_available")
                && rpm.is_some()
                && freshness == "fresh";
            serde_json::json!({
                "label": text(&row, "display_label").unwrap_or_else(|| "Fan endpoint".into()),
                "rpm": rpm,
                "availability": if available { "available" } else if rpm.is_some() && freshness == "stale" { "stale" } else { "unavailable" },
                "freshness": freshness,
                "collection_age_ms": integer(telemetry, "timestamp_ms").zip(integer(&row, "sampled_at_ms")).map(|(now, sampled)| now.saturating_sub(sampled)),
                "source_sample_age": "unknown",
                "physical_motion_verified": false,
            })
        })
        .collect::<Vec<_>>();

    let events = rows(telemetry, dbus_keys::TELEMETRY_THERMAL_DIAGNOSTICS_KEY, 64)
        .into_iter()
        .map(|row| {
            let source = text(&row, "source").unwrap_or_default();
            let source = match source.as_str() {
                "cpu.package" => "CPU package",
                "gpu.core" => "GPU core",
                "system" => "system",
                _ => "thermal sensor",
            };
            serde_json::json!({
                "timestamp_boottime_ms": integer(&row, "timestamp_ms"),
                "source": source,
                "severity": text(&row, "severity").unwrap_or_default(),
                "evidence": text(&row, "evidence").unwrap_or_default(),
                "explanation": text(&row, "explanation").unwrap_or_default(),
                "limitations": text(&row, "limitations").unwrap_or_default(),
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "telemetry_timestamp_ms": integer(telemetry, "timestamp_ms"),
        "primary": primary,
        "sensors": sensors,
        "sensor_inventory_availability": if telemetry.contains_key(dbus_keys::TELEMETRY_THERMAL_SENSORS_KEY) { "available" } else { "unavailable_or_unsupported" },
        "fans": fans,
        "history": histories,
        "history_availability": if telemetry.contains_key(dbus_keys::TELEMETRY_THERMAL_HISTORY_KEY) { "available" } else { "unavailable_or_unsupported" },
        "events": events,
        "safety_note": "Advisory read-only telemetry. No thermal hardware controls are invoked.",
    })
}

fn thermal_report_add_fan_state(
    report: &mut serde_json::Value,
    fan_state: &HashMap<String, zbus::zvariant::OwnedValue>,
) {
    use zbus::zvariant::OwnedValue;

    fn text(map: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
        map.get(key)
            .and_then(|value| <&str>::try_from(value).ok())
            .map(terminal_safe)
    }
    fn boolean(map: &HashMap<String, OwnedValue>, key: &str) -> Option<bool> {
        map.get(key).and_then(|value| bool::try_from(value).ok())
    }
    fn integer(map: &HashMap<String, OwnedValue>, key: &str) -> Option<u64> {
        map.get(key).and_then(|value| {
            u64::try_from(value)
                .ok()
                .or_else(|| u32::try_from(value).ok().map(u64::from))
        })
    }

    let mut fans_by_role =
        std::collections::BTreeMap::<&'static str, Vec<serde_json::Value>>::new();
    for fan in fan_state
        .get(dbus_keys::FAN_INFOS_KEY)
        .and_then(|value| <&zbus::zvariant::Array>::try_from(value).ok())
        .into_iter()
        .flat_map(|rows| rows.iter())
        .filter_map(|value| {
            let row = HashMap::<String, OwnedValue>::try_from(value.clone()).ok()?;
            let id = text(&row, dbus_keys::FAN_INFO_ID_KEY)?;
            let (role, label) = match id.as_str() {
                "asus-wmi:cpu" => ("cpu", "CPU fan"),
                "asus-wmi:gpu" => ("gpu", "GPU fan"),
                "asus-wmi:mid" => ("mid", "Mid fan"),
                _ => return None,
            };
            if text(&row, dbus_keys::FAN_INFO_MAPPING_CONFIDENCE_KEY).as_deref()
                != Some("hardware_label")
            {
                return None;
            }
            let freshness = text(&row, dbus_keys::FAN_INFO_FRESHNESS_KEY)
                .unwrap_or_else(|| "unknown".into());
            let rpm = integer(&row, dbus_keys::FAN_INFO_CURRENT_RPM_KEY);
            Some((role, serde_json::json!({
                "label": label,
                "rpm": if freshness == "fresh" { rpm } else { None },
                "availability": if freshness == "fresh" && rpm.is_some() { "available" } else { "unavailable" },
                "freshness": freshness,
                "collection_timestamp_ms": integer(&row, dbus_keys::FAN_INFO_SAMPLED_AT_MS_KEY),
                "driver_reported_mode": thermal_report_fan_mode(&row),
                "source_sample_age": "unknown",
                "control_eligible": boolean(&row, dbus_keys::FAN_INFO_CONTROLLABLE_KEY).unwrap_or(false),
                "physical_motion_verified": false,
            })))
        })
    {
        let (role, fan) = fan;
        fans_by_role.entry(role).or_default().push(fan);
    }
    let fans = fans_by_role
        .into_values()
        .filter_map(|mut matches| (matches.len() == 1).then(|| matches.remove(0)))
        .collect::<Vec<_>>();
    let guardian = serde_json::json!({
        "available": boolean(fan_state, dbus_keys::fan_guardian::AVAILABLE),
        "state": text(fan_state, dbus_keys::fan_guardian::STATE),
        "recovery_armed": boolean(fan_state, dbus_keys::fan_guardian::RECOVERY_ARMED),
        "recovery_attempts": integer(fan_state, dbus_keys::fan_guardian::RECOVERY_ATTEMPTS),
    });
    report["cooling"] = serde_json::json!({
        "control_access_mode": text(fan_state, "mode"),
        "driver_reported_mode": text(fan_state, "mode"),
        "driver_reported_mode_deprecated": true,
        "driver_reported_mode_note": "Deprecated compatibility field. This value is aggregate control access, not driver readback. Use control_access_mode and recognized_fans[].driver_reported_mode.",
        "firmware_state_confirmed": false,
        "guardian": guardian,
        "recognized_fans": fans,
    });
}

fn thermal_report_fan_mode(
    fan: &HashMap<String, zbus::zvariant::OwnedValue>,
) -> Option<&'static str> {
    use zbus::zvariant::OwnedValue;

    let readback = fan
        .get(dbus_keys::FAN_INFO_CURVE_READBACK_KEY)
        .and_then(|value| HashMap::<String, OwnedValue>::try_from(value.clone()).ok())?;
    let mode = readback.get(dbus_keys::fan_curves::ENABLE_MODE)?;
    let mode = u64::try_from(mode)
        .ok()
        .or_else(|| u32::try_from(mode).ok().map(u64::from))?;
    match mode {
        1 => Some("custom_curve"),
        2 => Some("auto"),
        _ => None,
    }
}

async fn cmd_profile_cycle() -> anyhow::Result<()> {
    use zbus::zvariant::OwnedValue;

    let connection = daemon_connection().await?;
    let proxy = daemon_proxy(&connection).await?;
    let choices: Vec<String> = proxy
        .call("GetProfileChoices", &())
        .await
        .context("could not read profile choices from rog-helperd")?;
    anyhow::ensure!(
        !choices.is_empty(),
        "profile cycling is unavailable: asusd did not advertise profile choices"
    );
    let state: HashMap<String, OwnedValue> = proxy
        .call("GetState", &())
        .await
        .context("could not read current profile from rog-helperd")?;
    let current = state
        .get(dbus_keys::state::PROFILE)
        .and_then(|value| <&str>::try_from(value).ok());
    let next = next_profile(&choices, current)
        .context("profile cycling is unavailable: no valid profile choices")?;
    proxy
        .call::<_, _, ()>("SetProfile", &(next,))
        .await
        .context("rog-helperd could not apply the next performance profile")?;
    println!("Requested profile: {next}");
    Ok(())
}

async fn cmd_lighting_brightness(action: BrightnessAction) -> anyhow::Result<()> {
    use zbus::zvariant::{OwnedValue, Value};

    let connection = daemon_connection().await?;
    let proxy = daemon_proxy(&connection).await?;
    let state: HashMap<String, OwnedValue> = proxy
        .call("GetState", &())
        .await
        .context("could not read keyboard lighting state from rog-helperd")?;
    let lighting: HashMap<String, OwnedValue> = state
        .get(dbus_keys::state::LIGHTING)
        .cloned()
        .and_then(|value| HashMap::<String, OwnedValue>::try_from(value).ok())
        .context("keyboard brightness is unavailable: no lighting state was reported")?;
    let supports_brightness = lighting
        .get(dbus_keys::lighting::SUPPORTS_BRIGHTNESS)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false);
    anyhow::ensure!(
        supports_brightness,
        "keyboard brightness is unsupported by the detected backend"
    );
    let current = lighting
        .get(dbus_keys::lighting::BRIGHTNESS)
        .and_then(|value| u8::try_from(value).ok())
        .context("keyboard brightness has no valid readback")?;
    let max = lighting
        .get(dbus_keys::lighting::MAX_BRIGHTNESS)
        .and_then(|value| u8::try_from(value).ok())
        .filter(|max| *max > 0)
        .context("keyboard brightness maximum is unavailable")?;
    let requested = next_brightness(current, max, action);
    let mut update = HashMap::new();
    update.insert(
        dbus_keys::lighting::BRIGHTNESS.to_string(),
        OwnedValue::try_from(Value::from(requested)).expect("u8 is a supported DBus value"),
    );
    proxy
        .call::<_, _, ()>("SetLighting", &(update,))
        .await
        .context("rog-helperd could not apply keyboard brightness")?;
    println!("Requested keyboard brightness: {requested}/{max}");
    Ok(())
}

async fn cmd_automation_pause() -> anyhow::Result<()> {
    let connection = daemon_connection().await?;
    daemon_proxy(&connection)
        .await?
        .call::<_, _, ()>("PauseAutomation", &())
        .await
        .context("rog-helperd could not pause automation")?;
    println!("Automation paused until explicitly resumed.");
    Ok(())
}

async fn cmd_automation_resume() -> anyhow::Result<()> {
    let connection = daemon_connection().await?;
    daemon_proxy(&connection)
        .await?
        .call::<_, _, ()>("ResumeAutomation", &())
        .await
        .context("rog-helperd could not resume automation")?;
    println!("Automation resumed.");
    Ok(())
}

fn next_profile<'a>(choices: &'a [String], current: Option<&str>) -> Option<&'a str> {
    if choices.is_empty() {
        return None;
    }
    let current_index = current.and_then(|name| choices.iter().position(|choice| choice == name));
    Some(choices[(current_index.map_or(0, |index| index + 1)) % choices.len()].as_str())
}

fn next_brightness(current: u8, max: u8, action: BrightnessAction) -> u8 {
    match action {
        BrightnessAction::Up => current.saturating_add(1).min(max),
        BrightnessAction::Down => current.saturating_sub(1).min(max),
        BrightnessAction::Toggle => {
            if current == 0 {
                max
            } else {
                0
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrivilegedInstallationStatus {
    ui_binary_installed: bool,
    daemon_binary_installed: bool,
    cli_binary_installed: bool,
    session_dbus_activation_installed: bool,
    user_systemd_unit_installed: bool,
    binary_installed: bool,
    systemd_unit_installed: bool,
    dbus_activation_installed: bool,
    dbus_policy_installed: bool,
    polkit_policy_installed: bool,
    udev_rule_installed: bool,
    device_detected: bool,
    symlink_valid: bool,
    descriptor_verified: bool,
    protocol: Option<String>,
}

fn probe_privileged_installation(root: &Path, dev_root: &Path) -> PrivilegedInstallationStatus {
    let scan = scan_native_aura_hid();
    let supported = scan.devices.iter().find(|device| device.protocol.is_some());
    let aura_alias = dev_root.join("rog-helper-aura");
    let symlink_valid = supported.is_some_and(|device| {
        let expected = dev_root.join(&device.diagnostics.hidraw_name);
        std::fs::canonicalize(&aura_alias).ok() == std::fs::canonicalize(expected).ok()
            && std::fs::canonicalize(&aura_alias).is_ok()
    });

    PrivilegedInstallationStatus {
        ui_binary_installed: root.join("usr/bin/rog-helper-ui").is_file(),
        daemon_binary_installed: root.join("usr/bin/rog-helperd").is_file(),
        cli_binary_installed: root.join("usr/bin/rog-helper").is_file(),
        session_dbus_activation_installed: root
            .join("usr/share/dbus-1/services/io.github.roghelper.Daemon.service")
            .is_file(),
        user_systemd_unit_installed: any_file(
            root,
            &[
                "usr/lib/systemd/user/rog-helperd.service",
                "lib/systemd/user/rog-helperd.service",
            ],
        ),
        binary_installed: root.join("usr/libexec/rog-helper-privileged").is_file(),
        systemd_unit_installed: any_file(
            root,
            &[
                "usr/lib/systemd/system/rog-helper-privileged.service",
                "lib/systemd/system/rog-helper-privileged.service",
            ],
        ),
        dbus_activation_installed: root
            .join("usr/share/dbus-1/system-services/io.github.roghelper.Privileged.service")
            .is_file(),
        dbus_policy_installed: root
            .join("usr/share/dbus-1/system.d/io.github.roghelper.Privileged.conf")
            .is_file(),
        polkit_policy_installed: root
            .join("usr/share/polkit-1/actions/io.github.roghelper.policy")
            .is_file(),
        udev_rule_installed: any_file(
            root,
            &[
                "usr/lib/udev/rules.d/60-rog-helper-aura.rules",
                "lib/udev/rules.d/60-rog-helper-aura.rules",
            ],
        ),
        device_detected: !scan.devices.is_empty(),
        symlink_valid,
        descriptor_verified: supported.is_some(),
        protocol: supported.and_then(|device| {
            device
                .protocol
                .map(|protocol| protocol.as_str().to_string())
        }),
    }
}

fn any_file(root: &Path, candidates: &[&str]) -> bool {
    candidates
        .iter()
        .any(|candidate| root.join(candidate).is_file())
}

fn map_bool(
    map: &std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
    key: &str,
) -> Option<bool> {
    map.get(key).and_then(|value| bool::try_from(value).ok())
}

fn map_u64(
    map: &std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
    key: &str,
) -> Option<u64> {
    map.get(key).and_then(|value| u64::try_from(value).ok())
}

fn installed_word(installed: bool) -> &'static str {
    if installed {
        "installed"
    } else {
        "missing"
    }
}

fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

fn optional_provider_status(names: &[&str]) -> &'static str {
    if names.iter().any(|name| binary_on_path(name)) {
        "installed (optional)"
    } else {
        "not installed (optional)"
    }
}

fn binary_on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|directory| directory.join(name).is_file())
    })
}

fn print_bool_status(
    map: &std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
    key: &str,
    label: &str,
) {
    let value = map_bool(map, key)
        .map(|value| if value { "yes" } else { "no" })
        .unwrap_or("unknown");
    println!("  {label}: {value}");
}

fn map_string(
    map: &std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
    key: &str,
) -> Option<String> {
    map.get(key)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(str::to_string)
}

async fn cmd_setup_check() -> anyhow::Result<()> {
    let hwmon = HwmonTelemetryProvider::default();
    let fan_caps = hwmon.fan_caps().unwrap_or_else(|error| {
        warn!("fan capability probe failed during setup check: {error}");
        FanCaps::from_fans(&[])
    });
    let cpu_caps = CpuTelemetryProvider::default().probe_caps();
    let (caps, lighting_diagnostics) = probe_device_caps().await?;
    let keyboard_paths = lighting_diagnostics
        .keyboard_backlight_brightness_path
        .into_iter()
        .collect();

    let status = probe_setup_status(
        RogHelperdProbe::ProbeSession,
        &caps,
        &cpu_caps,
        &fan_caps,
        keyboard_paths,
    )
    .await;
    println!("{}", status.to_report_text(true));
    let system = rog_providers::setup_assistant::inspect_setup_system();
    let plan = rog_providers::setup_assistant::plan_setup(&system, &status);
    println!(
        "{}",
        rog_providers::setup_assistant::format_setup_report(&system, &plan)
    );
    Ok(())
}

async fn cmd_services() -> anyhow::Result<()> {
    let re = Regex::new("(?i)asus|rog|aura|kbd|keyboard|led|rgb|supergfx|power|upower")?;
    let names = dbus::list_system_bus_names_matching(&re)
        .await
        .context("list system bus names")?;

    println!("System DBus names (filtered):");
    for n in &names {
        println!("  {n}");
    }
    if names.is_empty() {
        println!("  (none matched)");
    }

    println!();
    println!("systemd services (best-effort):");
    for svc in ["asusd", "supergfxd", "upower"] {
        match systemctl_unit_status(svc) {
            Some(state) => println!("  {svc}: {state}"),
            None => println!("  {svc}: (systemctl not available)"),
        }
    }

    Ok(())
}

async fn cmd_dbus(
    filter: &str,
    service: Option<&str>,
    path: &str,
    depth: Option<usize>,
    max_nodes: usize,
    timeout_ms: u64,
) -> anyhow::Result<()> {
    let re = Regex::new(&format!("(?i){filter}"))?;
    let names = dbus::list_system_bus_names_matching(&re)
        .await
        .context("list system bus names")?;

    println!("System DBus names (filtered):");
    for n in &names {
        println!("  {n}");
    }
    if names.is_empty() {
        println!("  (none matched)");
    }

    if let Some(svc) = service {
        println!();
        if let Some(depth) = depth {
            println!("Introspection walk: {svc} {path} (max depth {depth})");
            let nodes = dbus::system_walk_introspection(svc, path, depth, max_nodes, timeout_ms)
                .await
                .context("introspection walk")?;
            for n in nodes {
                println!();
                println!("Path: {}", n.path);
                if n.interfaces.is_empty() {
                    println!("  Interfaces: (none)");
                } else {
                    println!("  Interfaces:");
                    for i in n.interfaces {
                        println!("    {i}");
                    }
                }
                if !n.children.is_empty() {
                    println!("  Children:");
                    for c in n.children {
                        println!("    {c}");
                    }
                }
            }
        } else {
            println!("Introspect: {svc} {path}");
            let xml = dbus::system_introspect(svc, path, timeout_ms)
                .await
                .context("introspect")?;
            println!("{xml}");
        }
    }

    Ok(())
}

async fn cmd_sensors(root: Option<&std::path::Path>) -> anyhow::Result<()> {
    let provider = root
        .map(|p| HwmonTelemetryProvider::new(p.to_path_buf()))
        .unwrap_or_default();

    println!("hwmon devices:");
    let hwmons = provider.list_hwmon().context("list hwmon")?;
    for (name, path) in &hwmons {
        println!("  {name}: {}", path.display());
    }
    if hwmons.is_empty() {
        println!("  (none)");
    }

    println!();
    println!("telemetry snapshot:");
    let mut snap = provider.read_snapshot().context("read hwmon snapshot")?;
    let nvidia = NvidiaSmiTelemetryProvider::default();
    if let Ok(Some(sample)) = nvidia.read_telemetry().await {
        if let Some(temp) = sample.temperature_c {
            snap.temps_c.insert("nvidia-smi:gpu_temp".to_string(), temp);
            snap.gpu_temp_c.get_or_insert(temp);
        }
        snap.gpu_usage_percent = sample.usage_percent;
        snap.gpu_vram_used_bytes = sample.vram_used_bytes;
        snap.gpu_vram_total_bytes = sample.vram_total_bytes;
        snap.gpu_core_clock_mhz = sample.core_clock_mhz;
        snap.gpu_memory_clock_mhz = sample.memory_clock_mhz;
        snap.gpu_power_w = sample.power_w;
        snap.gpu_name = Some(sample.name);
        snap.gpu_uuid = Some(sample.uuid);
        snap.gpu_pci_bus_id = Some(sample.pci_bus_id);
        snap.gpu_index = Some(sample.index);
        snap.gpu_telemetry_provider = Some("nvidia-smi".to_string());
    }
    println!("  timestamp_ms: {}", snap.timestamp_ms);
    println!("  cpu_temp_c: {:?}", snap.cpu_temp_c);
    println!("  gpu_temp_c: {:?}", snap.gpu_temp_c);
    println!("  gpu_usage_percent: {:?}", snap.gpu_usage_percent);
    println!("  gpu_vram_used_bytes: {:?}", snap.gpu_vram_used_bytes);
    println!("  gpu_vram_total_bytes: {:?}", snap.gpu_vram_total_bytes);
    println!("  gpu_core_clock_mhz: {:?}", snap.gpu_core_clock_mhz);
    println!("  gpu_memory_clock_mhz: {:?}", snap.gpu_memory_clock_mhz);
    println!("  gpu_power_w: {:?}", snap.gpu_power_w);
    println!("  gpu_name: {:?}", snap.gpu_name);
    println!("  gpu_uuid: {:?}", snap.gpu_uuid);
    println!("  temps: {}", snap.temps_c.len());
    println!("  fans: {}", snap.fans_rpm.len());
    for fan in &snap.fan_rows {
        println!(
            "    {}: {} ({})",
            fan.display_label,
            fan.rpm
                .map(|rpm| format!("{rpm} rpm"))
                .unwrap_or_else(|| "RPM unavailable".to_string()),
            fan.input_path
        );
    }

    Ok(())
}

async fn cmd_fans() -> anyhow::Result<()> {
    let provider = HwmonTelemetryProvider::default();
    let fans = provider.list_fans().context("list fans")?;
    print_fan_caps(&provider.fan_caps().context("probe fan caps")?);
    println!();
    println!("Detected fans:");
    if fans.is_empty() {
        println!("  (none)");
        println!("  No fan hwmon inputs are exposed. This can be normal on some laptops/kernels.");
    }
    for fan in &fans {
        print_fan_info(fan, &fans);
    }
    println!();
    println!("Notes:");
    println!("  Diagnostics are read-only and do not require root. Candidate PWM/curve files do not authorize fan writes; a backend-specific safety and restore contract must be verified first.");
    Ok(())
}

async fn cmd_fan_caps() -> anyhow::Result<()> {
    let provider = HwmonTelemetryProvider::default();
    let caps = provider.fan_caps().context("probe fan caps")?;
    print_fan_caps(&caps);
    Ok(())
}

async fn cmd_caps() -> anyhow::Result<()> {
    let (caps, lighting_diagnostics) = probe_device_caps().await?;
    println!("{caps:#?}");
    println!();
    println!("{}", lighting_diagnostics.to_report_text());
    Ok(())
}

async fn probe_device_caps() -> anyhow::Result<(DeviceCaps, LightingDiagnostics)> {
    info!("probing DeviceCaps");

    let hwmon = HwmonTelemetryProvider::default();
    let snap = hwmon.read_snapshot().unwrap_or_else(|e| {
        warn!("hwmon failed: {e}");
        rog_core::TelemetrySnapshot::empty_now(0)
    });
    let lighting_probe = probe_lighting_diagnostics().await;

    let mut caps = DeviceCaps::unknown();
    caps.has_fan_reading = !snap.fans_rpm.is_empty();
    if let Ok(fan_caps) = hwmon.fan_caps() {
        caps.has_fan_reading = fan_caps.has_fan_reading;
        caps.has_fan_curves = fan_caps.has_fan_curves;
        caps.has_fan_manual_percent = fan_caps.has_fan_manual_percent;
        caps.has_fan_manual_rpm_target = fan_caps.has_fan_manual_rpm_target;
        caps.has_individual_fan_control = fan_caps.has_individual_fan_control;
        caps.has_fan_sync_control = fan_caps.has_fan_sync_control;
        caps.has_fan_boost = fan_caps.has_fan_boost;
        caps.fan_count = fan_caps.fan_count;
        caps.fan_backend = fan_caps.fan_backend;
        for endpoint in fan_caps.endpoints {
            caps.endpoints.push(format!("fan:{endpoint}"));
        }
        caps.notes.extend(fan_caps.notes);
        caps.notes.extend(fan_caps.warnings);
    }
    caps.has_kbd_backlight = lighting_probe.kbd_detected;
    caps.has_aura = lighting_probe.diagnostics.rgb_backend_detected;
    caps.lighting_backend = lighting_probe.diagnostics.active_backend.clone();
    let sysfs_writable = lighting_probe
        .kbd_backlight
        .as_ref()
        .map(KbdBacklightSysfs::can_set_brightness)
        .unwrap_or(false);
    caps.kbd_backlight_access = lighting_access_from_backend_flags(
        caps.has_aura,
        lighting_probe.kbd_backlight.is_some(),
        sysfs_writable,
        caps.has_kbd_backlight,
        lighting_probe.kbd_probe_error.as_deref(),
    );
    if let Some(aura) = &lighting_probe.aura {
        caps.endpoints.push(aura.endpoint_tag());
    }
    if let Some(err) = &lighting_probe.aura_probe_error {
        caps.notes.push(format!("asusd Aura probe failed: {err}"));
    }
    caps.notes.extend(lighting_probe.aura_notes.clone());
    caps.notes.push(lighting_probe.diagnostics.summary_line());
    if let Some(warning) = &lighting_probe.diagnostics.permission_warning {
        caps.notes.push(warning.clone());
    }
    if let Some(reason) = &lighting_probe.diagnostics.unavailable_reason {
        caps.notes.push(reason.clone());
    }
    if let Some(action) = &lighting_probe.diagnostics.recommended_action {
        caps.notes
            .push(format!("Lighting recommended action: {action}"));
    }
    if let Some(kbd) = &lighting_probe.kbd_backlight {
        caps.endpoints.push(format!("sysfs-led:{}", kbd.led_name()));
        caps.notes.push(format!(
            "Keyboard backlight via {} (max {}, writable={}).",
            kbd.led_name(),
            kbd.max_brightness(),
            kbd.can_set_brightness()
        ));
    }
    if let Some(err) = &lighting_probe.kbd_probe_error {
        caps.notes
            .push(format!("keyboard backlight probing failed: {err}"));
    }

    let (asusd, asusd_connect_error) = match AsusdPlatformProvider::connect_system().await {
        Ok(v) => (v, None),
        Err(e) => {
            warn!("asusd connect failed: {e}");
            (None, Some(e.to_string()))
        }
    };

    if let Some(asusd) = asusd {
        caps.endpoints
            .push(format!("asusd-platform:{}", asusd.endpoint_tag()));
        match asusd.probe_caps().await {
            Ok(pcaps) => {
                caps.has_profiles = pcaps.has_profiles;
                caps.has_charge_limit = pcaps.has_charge_limit;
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
            match asusd.get_profile().await {
                Ok(p) => caps.notes.push(format!("Current profile: {p:?}")),
                Err(e) => caps
                    .notes
                    .push(format!("could not read current profile from asusd: {e}")),
            }
        }
        if caps.has_charge_limit {
            match asusd.get_limit().await {
                Ok(l) => caps.notes.push(format!("Current charge limit: {}%", l.0)),
                Err(e) => caps
                    .notes
                    .push(format!("could not read charge limit from asusd: {e}")),
            }
        }
    } else if let Some(err) = &asusd_connect_error {
        caps.profile_access = backend_access_from_connect_error(
            Some(err.as_str()),
            "Install and start asusd to enable performance profiles.",
            "Performance profiles need asusd, but the system backend could not be reached right now.",
        );
        caps.charge_limit_access = backend_access_from_connect_error(
            Some(err.as_str()),
            "Install and start asusd to enable charge-limit control.",
            "Charge-limit control needs asusd, but the system backend could not be reached right now.",
        );
        caps.notes.push(format!("asusd connect failed: {err}"));
    } else {
        caps.profile_access = backend_access_from_connect_error(
            None,
            "Install and start asusd to enable performance profiles.",
            "Performance profiles need asusd, but the system backend could not be reached right now.",
        );
        caps.charge_limit_access = backend_access_from_connect_error(
            None,
            "Install and start asusd to enable charge-limit control.",
            "Charge-limit control needs asusd, but the system backend could not be reached right now.",
        );
        caps.notes.push(
            "asusd not detected; profile controls unavailable; probing the standard battery threshold fallback."
                .to_string(),
        );
    }

    if !caps.has_charge_limit {
        match PowerSupplySysfsProvider::default().charge_limit_control() {
            Ok(Some(control)) => {
                let direct = control.can_write_directly();
                let (helper_status, helper_api_version) = probe_lighting_helper_status().await;
                let helper_categories = helper_status
                    .get(dbus_keys::privileged_status::CATEGORIES_AVAILABLE)
                    .cloned()
                    .and_then(|value| Vec::<String>::try_from(value).ok())
                    .unwrap_or_default();
                let helper_ready = map_bool(
                    &helper_status,
                    dbus_keys::privileged_status::HELPER_COMPATIBLE,
                )
                .unwrap_or(false)
                    && helper_api_version == Some(PRIVILEGED_API_VERSION)
                    && map_bool(
                        &helper_status,
                        dbus_keys::privileged_status::POLKIT_AVAILABLE,
                    )
                    .unwrap_or(false)
                    && helper_categories
                        .iter()
                        .any(|category| category == "battery");
                caps.has_charge_limit = true;
                caps.battery_limit_backend = "power_supply_sysfs".to_string();
                caps.battery_limit_direct_write = direct;
                caps.battery_limit_privileged_write = !direct && helper_ready;
                caps.battery_limit_authorization = if direct {
                    "not_required"
                } else if helper_ready {
                    "required"
                } else {
                    "unavailable"
                }
                .to_string();
                caps.charge_limit_access = FeatureAvailability::new(
                    if direct || helper_ready {
                        FeatureAccessState::Available
                    } else {
                        FeatureAccessState::PermissionDenied
                    },
                    if direct {
                        "Battery charge-limit control is directly writable through the verified Linux power-supply threshold endpoint."
                    } else if helper_ready {
                        "Battery charge-limit control uses the verified Linux power-supply threshold endpoint and requires administrator authentication only when Apply is used."
                    } else {
                        "Battery charge-limit support is verified, but no authorized write route is currently available."
                    },
                );
                caps.endpoints
                    .push("power_supply:charge_control_end_threshold".to_string());
            }
            Ok(None) => {}
            Err(error) => caps
                .notes
                .push(format!("battery charge-limit fallback rejected: {error}")),
        }
    }

    let (supergfx, supergfx_connect_error) = match SupergfxProvider::connect_system().await {
        Ok(v) => (v, None),
        Err(e) => {
            warn!("supergfxd connect failed: {e}");
            (None, Some(e.to_string()))
        }
    };

    if let Some(supergfx) = supergfx {
        caps.endpoints
            .push(format!("supergfxd:{}", supergfx.endpoint_tag()));
        match supergfx.probe_caps().await {
            Ok(gcaps) => {
                caps.gpu_backend = "supergfxd".to_string();
                caps.has_gpu_modes = !gcaps.raw_supported_modes.is_empty();
                caps.gpu_supported_modes = gcaps.raw_supported_modes.clone();
                caps.gpu_external_authorization = "external_service".to_string();
                caps.gpu_switch_state = gcaps.switch_state;
                caps.gpu_switch_hint = gcaps.switch_hint.clone();
                caps.requires_logout_for_gpu_switch =
                    gcaps.switch_state == rog_core::GpuSwitchState::LogoutRequired;
                caps.requires_reboot_for_gpu_switch = gcaps.requires_reboot_hint
                    || gcaps.switch_state == rog_core::GpuSwitchState::RebootRequired;
                caps.gpu_mode_access = if !caps.has_gpu_modes {
                    FeatureAvailability::new(
                        FeatureAccessState::Unsupported,
                        "supergfxd is available, but this machine does not expose switchable GPU modes.",
                    )
                } else if gcaps.switch_state.blocks_new_switch() {
                    FeatureAvailability::new(
                        FeatureAccessState::TemporarilyUnavailable,
                        format!(
                            "supergfxd is waiting for a GPU transition to complete: {}",
                            gcaps.switch_hint
                        ),
                    )
                } else {
                    FeatureAvailability::new(
                        FeatureAccessState::Available,
                        "GPU mode switching is available through supergfxd; any authorization is owned by that external service.",
                    )
                };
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
                caps.gpu_switch_state = rog_core::GpuSwitchState::Unavailable;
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
            match supergfx.get_mode().await {
                Ok(m) => caps.notes.push(format!("Current GPU mode: {m:?}")),
                Err(e) => caps.notes.push(format!(
                    "could not read current GPU mode from supergfxd: {e}"
                )),
            }
        }
    } else if let Some(err) = &supergfx_connect_error {
        caps.gpu_backend = "none".to_string();
        caps.gpu_external_authorization = "unavailable".to_string();
        caps.gpu_switch_state = rog_core::GpuSwitchState::Unavailable;
        caps.gpu_switch_hint =
            "supergfxd was detected indirectly but its system API was unreachable.".to_string();
        caps.gpu_mode_access = backend_access_from_connect_error(
            Some(err.as_str()),
            "Install and start supergfxd to enable GPU mode switching.",
            "GPU mode switching needs supergfxd, but the system backend could not be reached right now.",
        );
        caps.notes.push(format!("supergfxd connect failed: {err}"));
    } else {
        caps.gpu_backend = "none".to_string();
        caps.gpu_external_authorization = "unavailable".to_string();
        caps.gpu_switch_state = rog_core::GpuSwitchState::Unavailable;
        caps.gpu_switch_hint =
            "supergfxd is not available; root access is not a substitute.".to_string();
        caps.gpu_mode_access = backend_access_from_connect_error(
            None,
            "Install and start supergfxd to enable GPU mode switching.",
            "GPU mode switching needs supergfxd, but the system backend could not be reached right now.",
        );
        caps.notes
            .push("supergfxd not detected; GPU mode controls disabled.".to_string());
    }

    // Include filtered DBus names as endpoints for diagnostics.
    let re = Regex::new("(?i)asus|rog|aura|kbd|keyboard|led|rgb|supergfx|power|upower")?;
    if let Ok(names) = dbus::list_system_bus_names_matching(&re).await {
        for n in names {
            caps.endpoints.push(format!("system-bus-name:{n}"));
        }
    }

    Ok((caps, lighting_probe.diagnostics))
}

async fn cmd_hardware_report() -> anyhow::Result<()> {
    let (caps, lighting) = probe_device_caps().await?;
    let hwmon = HwmonTelemetryProvider::default();
    let fan_caps = hwmon.fan_caps().unwrap_or_else(|_| FanCaps::from_fans(&[]));
    let fans = hwmon.list_fans().unwrap_or_default();
    let cpu_caps = CpuTelemetryProvider::default().probe_caps();
    let keyboard_paths = lighting
        .keyboard_backlight_brightness_path
        .clone()
        .into_iter()
        .collect();
    let setup = probe_setup_status(
        RogHelperdProbe::ProbeSession,
        &caps,
        &cpu_caps,
        &fan_caps,
        keyboard_paths,
    )
    .await;
    let nvidia = NvidiaSmiTelemetryProvider::default();
    let nvidia_status = match nvidia.probe().await {
        NvidiaSmiProbe::Available { gpu_names } => {
            format!("available ({})", gpu_names.join(", "))
        }
        NvidiaSmiProbe::NotFound => "not installed".to_string(),
        NvidiaSmiProbe::Unavailable(reason) => format!("unavailable ({reason})"),
    };
    let nvidia_sample = nvidia.read_telemetry().await.ok().flatten();

    println!("# rog-helper Hardware Validation Report");
    println!();
    println!("Generated by `rog-helper hardware-report` using read-only probes.");
    println!();
    println!("## Metadata");
    println!();
    println!(
        "- Tested date: {}",
        command_line("date", &["--iso-8601=seconds"])
    );
    println!("- rog-helper version: {}", env!("CARGO_PKG_VERSION"));
    println!("- Tester: (fill in)");
    println!();
    println!("## Machine");
    println!();
    println!("- Model: {}", machine_model());
    println!("- Distro: {}", distro_name());
    println!("- Kernel: {}", command_line("uname", &["-srmo"]));
    println!("- Desktop environment: {}", desktop_name());
    println!("- CPU: {}", cpu_name());
    println!("- GPU: {}", gpu_name(nvidia_sample.as_ref()));
    println!(
        "- BIOS / firmware: {}",
        read_trimmed("/sys/class/dmi/id/bios_version")
    );
    println!(
        "- `asusd` version: {}",
        first_available_command(&[("asusctl", &["--version"]), ("asusd", &["--version"])])
    );
    println!(
        "- `supergfxd` version: {}",
        first_available_command(&[
            ("supergfxctl", &["--version"]),
            ("supergfxd", &["--version"])
        ])
    );
    println!();
    println!("## Service Status");
    println!();
    println!(
        "- `rog-helperd`: {}",
        systemctl_user_unit_status("rog-helperd")
            .unwrap_or_else(|| "systemctl --user unavailable".to_string())
    );
    for service in ["asusd", "supergfxd", "upower"] {
        println!(
            "- `{service}`: {}",
            systemctl_unit_status(service).unwrap_or_else(|| "systemctl unavailable".to_string())
        );
    }
    println!("- `nvidia-smi`: {nvidia_status}");
    println!();
    println!("## Capability Summary");
    println!();
    println!("```text");
    println!("{caps:#?}");
    println!("```");
    println!();
    println!("## Sensors and Fan Mapping");
    println!();
    println!("- Fan backend: {}", fan_caps.fan_backend);
    println!("- Fan count: {}", fan_caps.fan_count);
    println!(
        "- Fan mapping confidence: {}",
        fan_caps.fan_mapping_confidence.as_str()
    );
    if fans.is_empty() {
        println!("- Fan endpoints: none detected");
    } else {
        for fan in &fans {
            println!(
                "- {} (`{}`): RPM {}, mapping {}, controllable {}, endpoints {}",
                fan.label,
                fan.id,
                fan.current_rpm
                    .map(|rpm| rpm.to_string())
                    .unwrap_or_else(|| "unavailable".to_string()),
                fan.mapping_confidence.as_str(),
                fan.controllable,
                fan.endpoints.join(", ")
            );
        }
    }
    println!();
    println!("## Permission and Dependency States");
    println!();
    println!("```text");
    println!("{}", setup.to_report_text(true));
    println!("```");
    println!();
    println!("## Lighting Backend");
    println!();
    println!("```text");
    println!("{}", lighting.to_report_text());
    println!("```");
    println!();
    println!("## Manual Results (fill in after testing)");
    println!();
    for field in [
        "Session daemon startup",
        "UI startup",
        "Tray visibility",
        "Session DBus introspection",
        "Profile control",
        "GPU mode control",
        "Battery limit",
        "Keyboard backlight",
        "CPU telemetry",
        "CPU write controls",
        "Unsupported or unverified items",
    ] {
        println!("- {field}:");
    }
    println!();
    println!("This report records observations only; it does not certify write support.");
    Ok(())
}

fn read_trimmed(path: &str) -> String {
    std::fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unavailable".to_string())
}

fn command_line(program: &str, args: &[&str]) -> String {
    let Ok(output) = Command::new(program).args(args).output() else {
        return "missing".to_string();
    };
    if !output.status.success() {
        return "unavailable".to_string();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(str::trim)
        .unwrap_or("unavailable")
        .to_string()
}

fn first_available_command(commands: &[(&str, &[&str])]) -> String {
    commands
        .iter()
        .map(|(program, args)| command_line(program, args))
        .find(|value| value != "missing" && value != "unavailable")
        .unwrap_or_else(|| "missing".to_string())
}

fn machine_model() -> String {
    let parts = [
        read_trimmed("/sys/class/dmi/id/sys_vendor"),
        read_trimmed("/sys/class/dmi/id/product_name"),
        read_trimmed("/sys/class/dmi/id/product_version"),
    ];
    let model = parts
        .into_iter()
        .filter(|value| value != "unavailable")
        .collect::<Vec<_>>()
        .join(" ");
    if model.is_empty() {
        "unavailable".to_string()
    } else {
        model
    }
}

fn distro_name() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|contents| {
            contents.lines().find_map(|line| {
                line.strip_prefix("PRETTY_NAME=")
                    .map(|value| value.trim_matches('"').to_string())
            })
        })
        .unwrap_or_else(|| "unavailable".to_string())
}

fn desktop_name() -> String {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("DESKTOP_SESSION"))
        .unwrap_or_else(|_| "unavailable".to_string());
    let session =
        std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown session".to_string());
    format!("{desktop} ({session})")
}

fn cpu_name() -> String {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|contents| {
            contents.lines().find_map(|line| {
                line.strip_prefix("model name")
                    .and_then(|line| line.split_once(':'))
                    .map(|(_, value)| value.trim().to_string())
            })
        })
        .unwrap_or_else(|| "unavailable".to_string())
}

fn gpu_name(nvidia: Option<&rog_providers::nvidia_smi::NvidiaGpuTelemetry>) -> String {
    if let Some(sample) = nvidia {
        return format!("{} ({})", sample.name, sample.pci_bus_id);
    }
    let Ok(output) = Command::new("lspci").output() else {
        return "unavailable".to_string();
    };
    if !output.status.success() {
        return "unavailable".to_string();
    }
    let gpus = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            lower.contains("vga compatible controller")
                || lower.contains("3d controller")
                || lower.contains("display controller")
        })
        .collect::<Vec<_>>()
        .join("; ");
    if gpus.is_empty() {
        "unavailable".to_string()
    } else {
        gpus
    }
}

fn print_fan_caps(caps: &FanCaps) {
    println!("Fan capabilities:");
    println!("  backend: {}", caps.fan_backend);
    println!("  fan_count: {}", caps.fan_count);
    println!("  has_fan_reading: {}", caps.has_fan_reading);
    println!("  has_fan_manual_percent: {}", caps.has_fan_manual_percent);
    println!(
        "  has_fan_manual_rpm_target: {}",
        caps.has_fan_manual_rpm_target
    );
    println!("  has_fan_curves: {}", caps.has_fan_curves);
    println!("  fan_curve_readable: {}", caps.fan_curve_readable);
    println!("  fan_curve_writable: {}", caps.fan_curve_writable);
    print_fan_write_policy("  ", &caps.fan_write_policy);
    println!(
        "  fan_mapping_confidence: {}",
        caps.fan_mapping_confidence.as_str()
    );
    println!(
        "  has_individual_fan_control: {}",
        caps.has_individual_fan_control
    );
    println!("  has_fan_sync_control: {}", caps.has_fan_sync_control);
    println!("  has_fan_boost: {}", caps.has_fan_boost);
    if !caps.endpoints.is_empty() {
        println!("  endpoints:");
        for endpoint in &caps.endpoints {
            println!("    {endpoint}");
        }
    }
    if !caps.notes.is_empty() {
        println!("  notes:");
        for note in &caps.notes {
            println!("    {note}");
        }
    }
    if !caps.warnings.is_empty() {
        println!("  warnings:");
        for warning in &caps.warnings {
            println!("    {warning}");
        }
    }
}

fn print_fan_info(fan: &FanInfo, fans: &[FanInfo]) {
    println!("  {} [{}]", fan.label, fan.id);
    println!(
        "    rpm: {}",
        fan.current_rpm
            .map(|rpm| rpm.to_string())
            .unwrap_or_else(|| "(unavailable)".to_string())
    );
    println!(
        "    percent: {}",
        fan.current_percent
            .map(|percent| format!("{percent}%"))
            .unwrap_or_else(|| "(not reported)".to_string())
    );
    println!("    backend: {}", fan.backend);
    println!("    mapping: {}", fan.mapping_confidence.as_str());
    println!("    controllable: {}", fan.controllable);
    println!("    manual_percent: {}", fan.supports_manual_percent);
    println!("    rpm_target: {}", fan.supports_manual_rpm_target);
    println!("    curve: {}", fan.supports_curve);
    println!("    auto_interface_detected: {}", fan.supports_auto);
    println!(
        "    driver_reported_auto: {}",
        fan.curve_readback
            .as_ref()
            .is_some_and(|readback| readback.enable_mode == 2)
    );
    println!(
        "    routine_auto_request: {}",
        if fan.backend == "asus-wmi-curve" {
            if rog_core::asus_auto_request_is_reported_noop(fans, Some(&fan.id)) {
                "no-op only; firmware state unverified"
            } else {
                "restricted; reset may reapply global thermal profile"
            }
        } else if fan.supports_auto {
            "backend interface available; operation scope backend-specific"
        } else {
            "unsupported"
        }
    );
    println!(
        "    emergency_recovery_available: {}",
        fan.fan_write_policy.recovery_available
    );
    println!("    direct_write_ready: {}", fan.direct_write);
    println!("    helper_write_ready: {}", fan.privileged_write);
    println!("    authorization: {}", fan.authorization);
    println!("    access_state: {}", fan.access_state);
    println!("    rollback_available: {}", fan.rollback_available);
    print_fan_write_policy("    ", &fan.fan_write_policy);
    if let Some(readback) = &fan.curve_readback {
        println!("    current_curve_source: backend_current");
        println!("    enable_mode: {}", readback.enable_mode);
        println!("    current_curve_points:");
        for (index, (point, raw_pwm)) in readback
            .curve
            .points
            .iter()
            .zip(&readback.raw_pwm)
            .enumerate()
        {
            println!(
                "      {}: {}C / {}% / raw_pwm={}",
                index + 1,
                point.temp_c,
                point.duty_percent,
                raw_pwm
            );
        }
    }
    if !fan.endpoints.is_empty() {
        println!("    endpoints:");
        for endpoint in &fan.endpoints {
            println!("      {endpoint}");
        }
    }
    for note in &fan.notes {
        println!("    note: {note}");
    }
    for warning in &fan.warnings {
        println!("    warning: {warning}");
    }
}

fn print_fan_write_policy(prefix: &str, policy: &rog_core::FanWritePolicyDecision) {
    println!("{prefix}curve_abi_detected: {}", policy.abi_detected);
    println!("{prefix}curve_readable: {}", policy.curve_readable);
    println!("{prefix}backend_writable: {}", policy.backend_writable);
    println!("{prefix}helper_ready: {}", fan_helper_readiness_label());
    println!(
        "{prefix}physical_validation_recorded: {}",
        policy.physical_validation_recorded
    );
    println!(
        "{prefix}custom_curve_authorized: {}",
        policy.custom_curve_authorized
    );
    println!("{prefix}recovery_available: {}", policy.recovery_available);
    println!("{prefix}write_support_state: {}", policy.state.as_str());
    println!("{prefix}write_support_reason: {}", policy.reason);
    println!("{prefix}write_support_explanation: {}", policy.explanation);
}

fn fan_helper_readiness_label() -> &'static str {
    "not_checked (provider-only diagnostic)"
}

async fn cmd_lighting_diagnostics() -> anyhow::Result<()> {
    let lighting_probe = probe_lighting_diagnostics().await;
    println!("{}", lighting_probe.diagnostics.to_report_text());
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SafeAuraStep {
    label: &'static str,
    mode: &'static str,
    primary: Option<&'static str>,
    secondary: Option<&'static str>,
    speed: Option<&'static str>,
    direction: Option<&'static str>,
}

fn safe_aura_sequence() -> Vec<SafeAuraStep> {
    vec![
        SafeAuraStep {
            label: "Static red",
            mode: "static",
            primary: Some("#FF0000"),
            secondary: None,
            speed: None,
            direction: None,
        },
        SafeAuraStep {
            label: "Static green",
            mode: "static",
            primary: Some("#00FF00"),
            secondary: None,
            speed: None,
            direction: None,
        },
        SafeAuraStep {
            label: "Static blue",
            mode: "static",
            primary: Some("#0000FF"),
            secondary: None,
            speed: None,
            direction: None,
        },
        SafeAuraStep {
            label: "Static white",
            mode: "static",
            primary: Some("#FFFFFF"),
            secondary: None,
            speed: None,
            direction: None,
        },
        SafeAuraStep {
            label: "Breathe red + blue",
            mode: "breathe",
            primary: Some("#FF0000"),
            secondary: Some("#0000FF"),
            speed: Some("medium"),
            direction: None,
        },
        SafeAuraStep {
            label: "Rainbow Cycle",
            mode: "rainbow-cycle",
            primary: None,
            secondary: None,
            speed: Some("medium"),
            direction: None,
        },
        SafeAuraStep {
            label: "Rainbow Wave right",
            mode: "rainbow-wave",
            primary: None,
            secondary: None,
            speed: Some("medium"),
            direction: Some("right"),
        },
        SafeAuraStep {
            label: "Rainbow Wave left",
            mode: "rainbow-wave",
            primary: None,
            secondary: None,
            speed: Some("medium"),
            direction: Some("left"),
        },
        SafeAuraStep {
            label: "Rainbow Wave up",
            mode: "rainbow-wave",
            primary: None,
            secondary: None,
            speed: Some("medium"),
            direction: Some("up"),
        },
        SafeAuraStep {
            label: "Rainbow Wave down",
            mode: "rainbow-wave",
            primary: None,
            secondary: None,
            speed: Some("medium"),
            direction: Some("down"),
        },
        SafeAuraStep {
            label: "Pulse white",
            mode: "pulse",
            primary: Some("#FFFFFF"),
            secondary: None,
            speed: Some("medium"),
            direction: None,
        },
    ]
}

fn safe_restore_step() -> SafeAuraStep {
    SafeAuraStep {
        label: "Restore neutral Static white",
        mode: "static",
        primary: Some("#FFFFFF"),
        secondary: None,
        speed: None,
        direction: None,
    }
}

fn safe_step_to_dbus(step: &SafeAuraStep) -> HashMap<String, zbus::zvariant::OwnedValue> {
    use zbus::zvariant::{OwnedValue, Value};

    fn owned(value: &'static str) -> OwnedValue {
        OwnedValue::try_from(Value::from(value)).expect("static string converts to OwnedValue")
    }

    let mut request = HashMap::new();
    request.insert("mode".to_string(), owned(step.mode));
    if let Some(value) = step.primary {
        request.insert("rgb_hex".to_string(), owned(value));
    }
    if let Some(value) = step.secondary {
        request.insert("secondary_rgb_hex".to_string(), owned(value));
    }
    if let Some(value) = step.speed {
        request.insert("speed".to_string(), owned(value));
    }
    if let Some(value) = step.direction {
        request.insert("direction".to_string(), owned(value));
    }
    request
}

async fn cmd_lighting_test(safe_sequence: bool, confirmed: bool) -> anyhow::Result<()> {
    use anyhow::bail;
    use std::time::Duration;
    use zbus::Proxy;

    if !safe_sequence {
        bail!("lighting-test requires --safe-sequence; no hardware write was performed");
    }

    let probe = probe_lighting_diagnostics().await;
    println!("{}", probe.diagnostics.to_report_text());
    println!();
    println!("Supervised G615JMR sequence plan");
    println!("================================");
    for (index, step) in safe_aura_sequence().iter().enumerate() {
        println!("{}. {}", index + 1, step.label);
    }
    println!("12. {}", safe_restore_step().label);
    println!();
    println!("Each accepted request has no hardware readback. A human must observe and record every result.");

    if !confirmed {
        println!("NO HARDWARE WRITE PERFORMED.");
        println!("After reviewing the identity and readiness above, rerun with --confirm-g615jmr-physical-write while supervising the keyboard.");
        return Ok(());
    }
    if probe.diagnostics.selected_backend_kind != LightingBackendKind::NativeAuraHid
        || probe.diagnostics.native_write_readiness != "ready_for_supervised_write"
    {
        bail!(
            "refusing physical validation: selected backend is '{}' and native readiness is '{}'; no hardware write was performed",
            probe.diagnostics.active_backend,
            probe.diagnostics.native_write_readiness
        );
    }

    let connection = zbus::Connection::session()
        .await
        .context("connect to the session D-Bus")?;
    let proxy = Proxy::new(
        &connection,
        "io.github.roghelper.Daemon",
        "/io/github/roghelper/Daemon",
        "io.github.roghelper.Daemon1",
    )
    .await
    .context("connect to rog-helperd")?;

    let steps = safe_aura_sequence();
    let mut failure = None;
    for step in &steps {
        println!("Requesting {}...", step.label);
        let result: zbus::Result<()> = proxy.call("SetLighting", &(safe_step_to_dbus(step),)).await;
        match result {
            Ok(()) => {
                println!("  accepted_no_readback — record observed / not observed / uncertain")
            }
            Err(error) => {
                failure = Some(anyhow::anyhow!("{} failed: {error}", step.label));
                break;
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    println!("Restoring neutral Static white...");
    let restore = safe_restore_step();
    let restore_result: zbus::Result<()> = proxy
        .call("SetLighting", &(safe_step_to_dbus(&restore),))
        .await;
    match &restore_result {
        Ok(()) => println!("  restore accepted_no_readback — confirm the visible Static state"),
        Err(error) => eprintln!("  restore failed: {error}"),
    }

    println!();
    println!("Human checklist (copy into the validation record):");
    for step in &steps {
        println!("- {}: observed / not observed / uncertain", step.label);
    }
    println!("- {}: observed / not observed / uncertain", restore.label);
    println!("This command does not mark the target physically validated.");

    if let Some(error) = failure {
        return Err(error);
    }
    restore_result.context("neutral Static restore was not accepted")?;
    Ok(())
}

#[derive(Debug)]
struct LightingProbe {
    kbd_backlight: Option<KbdBacklightSysfs>,
    kbd_detected: bool,
    kbd_probe_error: Option<String>,
    aura: Option<AuraProvider>,
    aura_probe_error: Option<String>,
    aura_notes: Vec<String>,
    diagnostics: LightingDiagnostics,
}

async fn probe_lighting_diagnostics() -> LightingProbe {
    let (kbd_backlight, kbd_probe_error) = match KbdBacklightSysfs::probe() {
        Ok(v) => (v, None),
        Err(e) => {
            warn!("kbd backlight probe failed: {e}");
            (None, Some(e.to_string()))
        }
    };
    let kbd_detected = kbd_backlight.is_some() || detect_kbd_backlight();

    let (aura, aura_probe, aura_notes, aura_probe_error) = match AuraProvider::probe_system().await
    {
        Ok(probe) => (probe.provider, probe.diagnostics, probe.notes, None),
        Err(e) => {
            warn!("asusd Aura probe failed: {e}");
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

    let (aura_state, aura_state_error) = if let Some(aura) = &aura {
        match aura.read_state().await {
            Ok(state) => (Some(state), None),
            Err(e) => (None, Some(e.to_string())),
        }
    } else {
        (None, None)
    };

    let mut diagnostics = build_lighting_diagnostics(
        kbd_backlight.as_ref(),
        kbd_detected,
        kbd_probe_error.as_deref(),
        aura.as_ref(),
        &aura_probe,
        aura_state.as_ref(),
        aura_state_error.as_deref(),
    );
    let native_aura_hid = scan_native_aura_hid();
    native_aura_hid.populate_diagnostics(&mut diagnostics);
    let native_supported = native_aura_hid
        .devices
        .iter()
        .any(|device| device.protocol.is_some());
    if !aura_probe.service_detected && native_supported {
        let caps = g615jm_lighting_caps();
        diagnostics.selected_backend_kind = LightingBackendKind::NativeAuraHid;
        diagnostics.capabilities = caps.clone();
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
        diagnostics.active_backend = "native-aura-hid".to_string();
        diagnostics.fallback_reason = Some(
            "Verified native Aura HID was selected for RGB/effects; sysfs remains the brightness fallback."
                .to_string(),
        );
        diagnostics.unavailable_reason = None;
        diagnostics.recommended_action = None;
    } else if aura_probe.service_detected && native_supported {
        diagnostics.probe_errors.push(
            "Verified native Aura HID was suppressed because an ASUS daemon owns a protected DBus name."
                .to_string(),
        );
    }

    enrich_native_aura_readiness(&mut diagnostics).await;

    LightingProbe {
        kbd_backlight,
        kbd_detected,
        kbd_probe_error,
        aura,
        aura_probe_error,
        aura_notes,
        diagnostics,
    }
}

async fn enrich_native_aura_readiness(diagnostics: &mut LightingDiagnostics) {
    use dbus_keys::privileged_status as keys;

    let install = probe_privileged_installation(Path::new("/"), Path::new("/dev"));
    let (status, helper_api_version) = probe_lighting_helper_status().await;
    let categories = status
        .get(keys::CATEGORIES_AVAILABLE)
        .cloned()
        .and_then(|value| Vec::<String>::try_from(value).ok())
        .unwrap_or_default();
    let supported_count = diagnostics
        .native_aura_hid_devices
        .iter()
        .filter(|device| device.supported)
        .count();

    diagnostics.helper_api_version = helper_api_version;
    diagnostics.helper_expected_api_version = Some(PRIVILEGED_API_VERSION);
    diagnostics.helper_compatible = map_bool(&status, keys::HELPER_COMPATIBLE).unwrap_or(false)
        && helper_api_version == Some(PRIVILEGED_API_VERSION);
    diagnostics.helper_lighting_category_available =
        categories.iter().any(|category| category == "lighting");
    diagnostics.polkit_available = map_bool(&status, keys::POLKIT_AVAILABLE).unwrap_or(false);
    diagnostics.aura_alias_present = Path::new("/dev/rog-helper-aura").exists();
    diagnostics.aura_alias_matches_selected_device = install.symlink_valid;
    diagnostics.physical_validation_recorded = G615JM_PHYSICAL_VALIDATION_RECORDED;
    diagnostics.native_write_readiness = native_aura_readiness_reason(
        supported_count,
        diagnostics.asusd_service_detected,
        diagnostics.helper_compatible,
        diagnostics.helper_lighting_category_available,
        diagnostics.polkit_available,
        diagnostics.aura_alias_present,
        diagnostics.aura_alias_matches_selected_device,
    )
    .to_string();
}

async fn probe_lighting_helper_status() -> (HashMap<String, zbus::zvariant::OwnedValue>, Option<u32>)
{
    use zbus::Proxy;

    let status = match zbus::Connection::session().await {
        Ok(connection) => match Proxy::new(
            &connection,
            "io.github.roghelper.Daemon",
            "/io/github/roghelper/Daemon",
            "io.github.roghelper.Daemon1",
        )
        .await
        {
            Ok(proxy) => proxy
                .call("GetPrivilegedStatus", &())
                .await
                .unwrap_or_default(),
            Err(_) => HashMap::new(),
        },
        Err(_) => HashMap::new(),
    };
    let helper_api = match zbus::Connection::system().await {
        Ok(connection) => match Proxy::new(
            &connection,
            PRIVILEGED_DBUS_NAME,
            PRIVILEGED_DBUS_PATH,
            PRIVILEGED_DBUS_INTERFACE,
        )
        .await
        {
            Ok(proxy) => proxy
                .call::<_, _, (u32, Vec<String>)>("GetCapabilities", &())
                .await
                .ok()
                .map(|(version, _)| version),
            Err(_) => None,
        },
        Err(_) => None,
    };
    (status, helper_api)
}

fn systemctl_unit_status(service: &str) -> Option<String> {
    systemctl_unit_status_with_scope(service, false)
}

fn systemctl_user_unit_status(service: &str) -> Option<String> {
    systemctl_unit_status_with_scope(service, true)
}

fn systemctl_unit_status_with_scope(service: &str, user: bool) -> Option<String> {
    let mut command = Command::new("systemctl");
    if user {
        command.arg("--user");
    }
    let output = command
        .args([
            "show",
            service,
            "-p",
            "LoadState",
            "-p",
            "ActiveState",
            "-p",
            "SubState",
            "--no-pager",
        ])
        .output()
        .ok()?;

    let txt = String::from_utf8_lossy(&output.stdout);
    let mut load = None;
    let mut active = None;
    let mut sub = None;
    for line in txt.lines() {
        if let Some(v) = line.strip_prefix("LoadState=") {
            load = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("ActiveState=") {
            active = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("SubState=") {
            sub = Some(v.trim().to_string());
        }
    }

    let load = load?;
    let active = active.unwrap_or_else(|| "unknown".to_string());
    let sub = sub.unwrap_or_else(|| "unknown".to_string());

    if load == "not-found" {
        Some("not-found".to_string())
    } else {
        Some(format!("{active} ({sub})"))
    }
}

fn detect_kbd_backlight() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/leds") else {
        return false;
    };
    for ent in entries.flatten() {
        let Some(name) = ent.file_name().to_str().map(|s| s.to_ascii_lowercase()) else {
            continue;
        };
        if name.contains("kbd") || (name.contains("asus") && name.contains("keyboard")) {
            return true;
        }
    }
    false
}

fn backend_access_from_connect_error(
    connect_error: Option<&str>,
    missing_backend_reason: &'static str,
    temporarily_unavailable_reason: &'static str,
) -> FeatureAvailability {
    if connect_error.is_some() {
        FeatureAvailability::new(
            FeatureAccessState::TemporarilyUnavailable,
            temporarily_unavailable_reason,
        )
    } else {
        FeatureAvailability::new(FeatureAccessState::MissingBackend, missing_backend_reason)
    }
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
    } else if sysfs_probe_error.is_some() || sysfs_detected {
        FeatureAvailability::new(
            FeatureAccessState::TemporarilyUnavailable,
            "Keyboard backlight hardware was detected, but the backend could not be opened right now.",
        )
    } else {
        FeatureAvailability::new(
            FeatureAccessState::Unsupported,
            "No keyboard lighting control was detected on this machine.",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_only_fan_diagnostics_do_not_claim_helper_readiness() {
        assert_eq!(
            fan_helper_readiness_label(),
            "not_checked (provider-only diagnostic)"
        );
    }

    #[test]
    fn profile_cycle_uses_discovered_order_and_wraps() {
        let choices = vec![
            "Silent".to_string(),
            "Balanced".to_string(),
            "Turbo".to_string(),
        ];
        assert_eq!(next_profile(&choices, Some("Silent")), Some("Balanced"));
        assert_eq!(next_profile(&choices, Some("Turbo")), Some("Silent"));
        assert_eq!(next_profile(&choices, Some("unknown")), Some("Silent"));
        assert_eq!(next_profile(&[], None), None);
    }

    #[test]
    fn brightness_actions_respect_hardware_bounds() {
        assert_eq!(next_brightness(0, 3, BrightnessAction::Up), 1);
        assert_eq!(next_brightness(3, 3, BrightnessAction::Up), 3);
        assert_eq!(next_brightness(0, 3, BrightnessAction::Down), 0);
        assert_eq!(next_brightness(2, 3, BrightnessAction::Down), 1);
        assert_eq!(next_brightness(0, 3, BrightnessAction::Toggle), 3);
        assert_eq!(next_brightness(2, 3, BrightnessAction::Toggle), 0);
    }

    #[test]
    fn semantic_actions_parse_without_exposing_gpu_switching() {
        assert!(matches!(
            Cli::try_parse_from(["rog-helper", "profile", "cycle"])
                .unwrap()
                .cmd,
            Cmd::Profile {
                command: ProfileCmd::Cycle
            }
        ));
        assert!(matches!(
            Cli::try_parse_from(["rog-helper", "lighting", "brightness", "up"])
                .unwrap()
                .cmd,
            Cmd::Lighting {
                command: Some(LightingCmd::Brightness {
                    action: BrightnessAction::Up
                })
            }
        ));
        assert!(matches!(
            Cli::try_parse_from(["rog-helper", "automation", "pause"])
                .unwrap()
                .cmd,
            Cmd::Automation {
                command: AutomationCmd::Pause
            }
        ));
        assert!(Cli::try_parse_from(["rog-helper", "gpu", "switch"]).is_err());
    }

    #[test]
    fn setup_check_is_a_first_class_cli_command() {
        let cli = Cli::try_parse_from(["rog-helper", "setup-check"]).unwrap();
        assert!(matches!(cli.cmd, Cmd::SetupCheck));
    }

    #[test]
    fn hardware_report_is_a_first_class_cli_command() {
        let cli = Cli::try_parse_from(["rog-helper", "hardware-report"]).unwrap();
        assert!(matches!(cli.cmd, Cmd::HardwareReport));
    }

    #[test]
    fn thermal_report_command_is_read_only_and_supports_json() {
        assert!(matches!(
            Cli::try_parse_from(["rog-helper", "thermal-report"])
                .unwrap()
                .cmd,
            Cmd::ThermalReport { json: false }
        ));
        assert!(matches!(
            Cli::try_parse_from(["rog-helper", "thermal-report", "--json"])
                .unwrap()
                .cmd,
            Cmd::ThermalReport { json: true }
        ));
    }

    #[test]
    fn thermal_report_redacts_raw_sensor_and_hardware_identifiers() {
        use zbus::zvariant::{OwnedValue, Value};
        fn owned<T: Into<Value<'static>>>(value: T) -> OwnedValue {
            OwnedValue::try_from(value.into()).unwrap()
        }

        let sensor = HashMap::<String, OwnedValue>::from([
            (
                "id".into(),
                owned("/sys/devices/private-serial-123/hwmon0/temp1"),
            ),
            (
                "original_label".into(),
                owned("/sys/devices/private-serial-123/temp1"),
            ),
            ("component".into(), owned("unknown")),
            ("unit".into(), owned("°C")),
            ("availability".into(), owned("available")),
            ("identity_confidence".into(), owned("low")),
            ("value".into(), OwnedValue::from(51.0_f64)),
            ("collected_at_ms".into(), OwnedValue::from(42_u64)),
        ]);
        let mut telemetry = HashMap::new();
        telemetry.insert("cpu_temp_c".into(), OwnedValue::from(61.0_f64));
        telemetry.insert("timestamp_ms".into(), OwnedValue::from(42_u64));
        telemetry.insert(
            dbus_keys::TELEMETRY_THERMAL_SENSORS_KEY.into(),
            owned(vec![sensor]),
        );
        let fan = HashMap::<String, OwnedValue>::from([(
            "display_label".into(),
            owned("/sys/devices/private-serial-123/fan1_input"),
        )]);
        telemetry.insert(dbus_keys::TELEMETRY_FAN_ROWS_KEY.into(), owned(vec![fan]));
        let report = thermal_report_from_dbus(&telemetry).to_string();
        assert!(report.contains("61.0"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&report).unwrap()["primary"]["cpu"]
                ["availability"],
            "available"
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&report).unwrap()["primary"]["cpu"]
                ["thermal_throttling_status"],
            "unavailable"
        );
        assert!(report.contains("redacted hardware path"));
        assert!(!report.contains("private-serial-123"));
        assert!(!report.contains("/sys/devices"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&report).unwrap()["fans"][0]["label"],
            "redacted hardware path"
        );
    }

    #[test]
    fn terminal_report_sanitizes_control_characters_and_marks_stale_rpm() {
        use zbus::zvariant::{OwnedValue, Value};
        fn owned<T: Into<Value<'static>>>(value: T) -> OwnedValue {
            OwnedValue::try_from(value.into()).unwrap()
        }

        assert_eq!(terminal_safe("CPU\n\u{1b}[2J"), "CPU  [2J");
        let fan = HashMap::<String, OwnedValue>::from([
            ("display_label".into(), owned("CPU Fan")),
            ("rpm".into(), OwnedValue::from(2200_u32)),
            ("freshness".into(), owned("stale")),
            ("telemetry_available".into(), OwnedValue::from(true)),
        ]);
        let mut telemetry = HashMap::new();
        telemetry.insert(dbus_keys::TELEMETRY_FAN_ROWS_KEY.into(), owned(vec![fan]));
        let report = thermal_report_from_dbus(&telemetry);
        assert_eq!(report["fans"][0]["availability"], "stale");
        assert_eq!(report["fans"][0]["rpm"], 2200);
    }

    #[test]
    fn thermal_report_includes_only_verified_fan_roles_and_driver_mode() {
        use zbus::zvariant::{OwnedValue, Value};
        fn owned<T: Into<Value<'static>>>(value: T) -> OwnedValue {
            OwnedValue::try_from(value.into()).unwrap()
        }
        let fan = HashMap::<String, OwnedValue>::from([
            (dbus_keys::FAN_INFO_ID_KEY.into(), owned("asus-wmi:cpu")),
            (
                dbus_keys::FAN_INFO_MAPPING_CONFIDENCE_KEY.into(),
                owned("hardware_label"),
            ),
            (
                dbus_keys::FAN_INFO_CURRENT_RPM_KEY.into(),
                OwnedValue::from(0_u64),
            ),
            (dbus_keys::FAN_INFO_FRESHNESS_KEY.into(), owned("fresh")),
            (
                dbus_keys::FAN_INFO_CONTROLLABLE_KEY.into(),
                OwnedValue::from(false),
            ),
            (
                dbus_keys::FAN_INFO_CURVE_READBACK_KEY.into(),
                owned(HashMap::from([(
                    dbus_keys::fan_curves::ENABLE_MODE.to_string(),
                    OwnedValue::from(2_u64),
                )])),
            ),
        ]);
        let mut state = HashMap::new();
        state.insert(dbus_keys::FAN_INFOS_KEY.into(), owned(vec![fan]));
        state.insert("mode".into(), owned("read_only"));
        state.insert(
            dbus_keys::fan_guardian::AVAILABLE.into(),
            OwnedValue::from(true),
        );
        state.insert(
            dbus_keys::fan_guardian::STATE.into(),
            owned("ready_unarmed"),
        );
        state.insert(
            dbus_keys::fan_guardian::RECOVERY_ARMED.into(),
            OwnedValue::from(false),
        );
        let mut report = serde_json::json!({});
        thermal_report_add_fan_state(&mut report, &state);
        assert_eq!(report["cooling"]["control_access_mode"], "read_only");
        assert_eq!(report["cooling"]["driver_reported_mode"], "read_only");
        assert_eq!(report["cooling"]["driver_reported_mode_deprecated"], true);
        assert_eq!(report["cooling"]["firmware_state_confirmed"], false);
        assert_eq!(report["cooling"]["guardian"]["recovery_armed"], false);
        assert_eq!(report["cooling"]["recognized_fans"][0]["rpm"], 0);
        assert_eq!(
            report["cooling"]["recognized_fans"][0]["driver_reported_mode"],
            "auto"
        );
        assert_eq!(
            report["cooling"]["recognized_fans"][0]["control_eligible"],
            false
        );
    }

    #[test]
    fn privileged_status_is_a_first_class_cli_command() {
        let cli = Cli::try_parse_from(["rog-helper", "privileged-status"]).unwrap();
        assert!(matches!(cli.cmd, Cmd::PrivilegedStatus));
    }

    #[test]
    fn lighting_test_requires_an_explicit_exact_target_confirmation_flag() {
        let cli = Cli::try_parse_from(["rog-helper", "lighting-test", "--safe-sequence"])
            .expect("dry-run form parses");
        assert!(matches!(
            cli.cmd,
            Cmd::LightingTest {
                safe_sequence: true,
                confirm_g615jmr_physical_write: false
            }
        ));
    }

    #[test]
    fn safe_sequence_is_fixed_high_level_and_ends_with_a_separate_restore() {
        let steps = safe_aura_sequence();
        assert_eq!(steps.len(), 11);
        assert_eq!(steps[0].label, "Static red");
        assert_eq!(steps[4].secondary, Some("#0000FF"));
        assert_eq!(
            steps
                .iter()
                .filter_map(|step| step.direction)
                .collect::<Vec<_>>(),
            vec!["right", "left", "up", "down"]
        );
        let restore = safe_restore_step();
        assert_eq!(restore.mode, "static");
        for step in steps.iter().chain(std::iter::once(&restore)) {
            let request = safe_step_to_dbus(step);
            assert!(request.keys().all(|key| matches!(
                key.as_str(),
                "mode" | "rgb_hex" | "secondary_rgb_hex" | "speed" | "direction"
            )));
        }
    }

    #[test]
    fn native_readiness_fails_closed_in_priority_order() {
        assert_eq!(
            native_aura_readiness_reason(0, false, true, true, true, true, true),
            "identity_mismatch"
        );
        assert_eq!(
            native_aura_readiness_reason(2, false, true, true, true, true, true),
            "ambiguous_candidates"
        );
        assert_eq!(
            native_aura_readiness_reason(1, true, true, true, true, true, true),
            "suppressed_by_asusd_owner"
        );
        assert_eq!(
            native_aura_readiness_reason(1, false, false, true, true, true, true),
            "helper_incompatible_or_unreachable"
        );
        assert_eq!(
            native_aura_readiness_reason(1, false, true, false, true, true, true),
            "lighting_category_missing"
        );
        assert_eq!(
            native_aura_readiness_reason(1, false, true, true, false, true, true),
            "polkit_missing"
        );
        assert_eq!(
            native_aura_readiness_reason(1, false, true, true, true, false, false),
            "aura_alias_missing"
        );
        assert_eq!(
            native_aura_readiness_reason(1, false, true, true, true, true, false),
            "aura_alias_mismatch"
        );
        assert_eq!(
            native_aura_readiness_reason(1, false, true, true, true, true, true),
            rog_core::NATIVE_AURA_WRITE_UNAVAILABLE_REASON
        );
    }

    #[test]
    fn backend_connect_status_maps_missing_backend_without_error() {
        let availability = backend_access_from_connect_error(
            None,
            "missing backend reason",
            "temporarily unavailable reason",
        );

        assert_eq!(availability.status, FeatureAccessState::MissingBackend);
        assert_eq!(availability.reason, "missing backend reason");
    }

    #[test]
    fn backend_connect_status_maps_error_to_temporarily_unavailable() {
        let availability = backend_access_from_connect_error(
            Some("dbus timeout"),
            "missing backend reason",
            "temporarily unavailable reason",
        );

        assert_eq!(
            availability.status,
            FeatureAccessState::TemporarilyUnavailable
        );
        assert_eq!(availability.reason, "temporarily unavailable reason");
    }

    #[test]
    fn lighting_access_fallbacks_match_provider_priority() {
        assert_eq!(
            lighting_access_from_backend_flags(true, false, false, false, None).status,
            FeatureAccessState::Available
        );
        assert_eq!(
            lighting_access_from_backend_flags(false, true, true, true, None).status,
            FeatureAccessState::Available
        );
        assert_eq!(
            lighting_access_from_backend_flags(false, false, false, false, None).status,
            FeatureAccessState::Unsupported
        );
    }
}
