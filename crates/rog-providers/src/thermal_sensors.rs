use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rog_core::ThermalSensor;

const MAX_SENSORS: usize = 128;

#[derive(Debug, Clone)]
pub struct ThermalSensorProvider {
    hwmon_root: PathBuf,
    thermal_root: PathBuf,
}

impl Default for ThermalSensorProvider {
    fn default() -> Self {
        Self::new("/sys/class/hwmon", "/sys/class/thermal")
    }
}

impl ThermalSensorProvider {
    pub fn new(hwmon_root: impl Into<PathBuf>, thermal_root: impl Into<PathBuf>) -> Self {
        Self {
            hwmon_root: hwmon_root.into(),
            thermal_root: thermal_root.into(),
        }
    }

    /// Reads only kernel temperature inputs; no fan or control endpoints are opened.
    pub fn read_sensors(&self) -> Vec<ThermalSensor> {
        let now = now_ms();
        let mut sensors = Vec::new();
        if let Ok(devices) = fs::read_dir(&self.hwmon_root) {
            for device in devices.flatten() {
                let path = device.path();
                let hwname = fs::read_to_string(path.join("name"))
                    .map(|value| value.trim().to_string())
                    .unwrap_or_else(|_| "unknown".into());
                let identity = fs::canonicalize(path.join("device"))
                    .ok()
                    .and_then(|value| {
                        value
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| device.file_name().to_string_lossy().into_owned());
                let Ok(entries) = fs::read_dir(&path) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let file = entry.file_name().to_string_lossy().into_owned();
                    if !file.starts_with("temp") || !file.ends_with("_input") {
                        continue;
                    }
                    let channel = file.trim_end_matches("_input");
                    let label = fs::read_to_string(path.join(format!("{channel}_label")))
                        .ok()
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| channel.to_string());
                    let key = bounded(format!("hwmon:{hwname}:{identity}:{channel}"));
                    sensors.push(sensor(
                        key,
                        bounded(label),
                        &bounded(hwname.clone()),
                        "hwmon",
                        now,
                        read_temperature(&entry.path()),
                    ));
                    if sensors.len() == MAX_SENSORS {
                        return sensors;
                    }
                }
            }
        }
        if let Ok(zones) = fs::read_dir(&self.thermal_root) {
            for zone in zones.flatten() {
                let path = zone.path();
                let name = zone.file_name().to_string_lossy().into_owned();
                if !name.starts_with("thermal_zone") {
                    continue;
                }
                let original = fs::read_to_string(path.join("type"))
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| name.clone());
                sensors.push(sensor(
                    bounded(format!("acpi:{name}")),
                    bounded(original),
                    "ACPI thermal zone",
                    "thermal",
                    now,
                    read_temperature(&path.join("temp")),
                ));
                if sensors.len() == MAX_SENSORS {
                    break;
                }
            }
        }
        sensors.sort_by(|a, b| a.id.cmp(&b.id));
        sensors
    }
}

fn sensor(
    id: String,
    label: String,
    provider_name: &str,
    provider: &str,
    now: u64,
    reading: (Option<f32>, &'static str, Option<String>),
) -> ThermalSensor {
    let (value, availability, reason) = reading;
    ThermalSensor {
        id: bounded(id),
        original_label: bounded(label.clone()),
        name: bounded(label),
        component: "unknown".into(),
        value,
        unit: "°C".into(),
        provider: bounded(format!("{provider}:{provider_name}")),
        collected_at_ms: now,
        last_successful_at_ms: value.map(|_| now),
        hardware_sample_age_ms: None,
        availability: availability.into(),
        identity_confidence: "unknown".into(),
        diagnostic_reason: reason,
    }
}

fn read_temperature(path: &Path) -> (Option<f32>, &'static str, Option<String>) {
    match fs::read_to_string(path) {
        Ok(raw) => match parse_millicelsius(&raw) {
            Some(value) => (Some(value), "available", None),
            None => (
                None,
                "malformed",
                Some("temperature input is not a valid plausible millidegree value".into()),
            ),
        },
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => (
            None,
            "permission_denied",
            Some("permission denied reading temperature input".into()),
        ),
        Err(_) => (
            None,
            "temporarily_unavailable",
            Some("temperature input could not be read".into()),
        ),
    }
}

fn bounded(value: String) -> String {
    value.chars().take(256).collect()
}

fn parse_millicelsius(raw: &str) -> Option<f32> {
    let value = raw.trim().parse::<i64>().ok()? as f32 / 1000.0;
    (value.is_finite() && (-100.0..=250.0).contains(&value)).then_some(value)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> PathBuf {
        std::env::temp_dir().join(format!(
            "rog-thermal-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn discovers_labeled_hwmon_and_acpi_without_guessing_component_identity() {
        let root = fixture();
        let hwmon = root.join("hwmon/hwmon0");
        let zone = root.join("thermal/thermal_zone0");
        fs::create_dir_all(&hwmon).unwrap();
        fs::create_dir_all(&zone).unwrap();
        fs::write(hwmon.join("name"), "coretemp\n").unwrap();
        fs::write(hwmon.join("temp1_input"), "51000\n").unwrap();
        fs::write(hwmon.join("temp1_label"), "Package id 0\n").unwrap();
        fs::write(zone.join("type"), "x86_pkg_temp\n").unwrap();
        fs::write(zone.join("temp"), "52000\n").unwrap();
        let sensors =
            ThermalSensorProvider::new(root.join("hwmon"), root.join("thermal")).read_sensors();
        assert_eq!(sensors.len(), 2);
        assert!(sensors.iter().all(|sensor| sensor.component == "unknown"));
        assert!(sensors
            .iter()
            .any(|sensor| sensor.original_label == "Package id 0" && sensor.value == Some(51.0)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_malformed_and_implausible_inputs() {
        assert_eq!(parse_millicelsius("invalid"), None);
        assert_eq!(parse_millicelsius("999999"), None);
        assert_eq!(parse_millicelsius("42000"), Some(42.0));
        assert_eq!(
            read_temperature(Path::new("/missing/thermal/temp")).1,
            "temporarily_unavailable"
        );
    }

    #[test]
    fn caps_discovery_and_preserves_malformed_sensor_state() {
        let root = fixture();
        let hwmon = root.join("hwmon/hwmon0");
        fs::create_dir_all(&hwmon).unwrap();
        fs::write(hwmon.join("name"), "fixture\n").unwrap();
        for channel in 1..=MAX_SENSORS + 1 {
            fs::write(hwmon.join(format!("temp{channel}_input")), "broken\n").unwrap();
        }
        let sensors =
            ThermalSensorProvider::new(root.join("hwmon"), root.join("missing")).read_sensors();
        assert_eq!(sensors.len(), MAX_SENSORS);
        assert!(sensors.iter().all(|sensor| sensor.value.is_none()));
        assert!(sensors
            .iter()
            .all(|sensor| sensor.availability == "malformed"));
        let _ = fs::remove_dir_all(root);
    }
}
