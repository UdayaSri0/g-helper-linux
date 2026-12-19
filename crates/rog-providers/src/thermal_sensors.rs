use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rog_core::ThermalSensor;

const MAX_SENSORS: usize = 128;
const MAX_CANDIDATES_PER_SOURCE: usize = 256;
const LAST_SUCCESS_RETENTION: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone)]
struct LastSuccess {
    collected_at_ms: u64,
    last_seen: Instant,
}

#[derive(Debug, Clone)]
pub struct ThermalSensorProvider {
    hwmon_root: PathBuf,
    thermal_root: PathBuf,
    last_successful: BTreeMap<String, LastSuccess>,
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
            last_successful: BTreeMap::new(),
        }
    }

    /// Reads only kernel temperature inputs; no fan or control endpoints are opened.
    pub fn read_sensors(&mut self) -> Vec<ThermalSensor> {
        let now = now_ms();
        let observed_at = Instant::now();
        self.last_successful.retain(|_, cached| {
            observed_at.duration_since(cached.last_seen) <= LAST_SUCCESS_RETENTION
        });
        let mut candidates_by_identity = BTreeMap::<String, Vec<(PathBuf, ThermalSensor)>>::new();
        let mut hwmon_candidates = 0;
        if let Ok(devices) = fs::read_dir(&self.hwmon_root) {
            let mut devices = devices.flatten().collect::<Vec<_>>();
            devices.sort_by_key(|device| device.file_name());
            'hwmon: for device in devices {
                let path = device.path();
                let hwname = fs::read_to_string(path.join("name"))
                    .map(|value| value.trim().to_string())
                    .unwrap_or_else(|_| "unknown".into());
                let (identity, confidence) = device_identity(&path, "hwmon");
                let Ok(entries) = fs::read_dir(&path) else {
                    continue;
                };
                let mut entries = entries.flatten().collect::<Vec<_>>();
                entries.sort_by_key(|entry| entry.file_name());
                for entry in entries {
                    let file = entry.file_name().to_string_lossy().into_owned();
                    if !file.starts_with("temp") || !file.ends_with("_input") {
                        continue;
                    }
                    if hwmon_candidates == MAX_CANDIDATES_PER_SOURCE {
                        break 'hwmon;
                    }
                    hwmon_candidates += 1;
                    let channel = file.trim_end_matches("_input");
                    let label = fs::read_to_string(path.join(format!("{channel}_label")))
                        .ok()
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| channel.to_string());
                    let key = stable_identity(format!("{identity}:{channel}"));
                    candidates_by_identity
                        .entry(key.clone())
                        .or_default()
                        .push((
                            path.clone(),
                            sensor(
                                key,
                                bounded(label),
                                &bounded(hwname.clone()),
                                "hwmon",
                                confidence,
                                now,
                                read_temperature(&entry.path()),
                            ),
                        ));
                }
            }
        }
        let mut thermal_candidates = 0;
        if let Ok(zones) = fs::read_dir(&self.thermal_root) {
            let mut zones = zones.flatten().collect::<Vec<_>>();
            zones.sort_by_key(|zone| zone.file_name());
            for zone in zones {
                let path = zone.path();
                let name = zone.file_name().to_string_lossy().into_owned();
                if !name.starts_with("thermal_zone") {
                    continue;
                }
                if thermal_candidates == MAX_CANDIDATES_PER_SOURCE {
                    break;
                }
                thermal_candidates += 1;
                let original = fs::read_to_string(path.join("type"))
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| name.clone());
                let (identity, confidence) = device_identity(&path, "thermal");
                let key = stable_identity(format!("thermal:{identity}:temp"));
                candidates_by_identity
                    .entry(key.clone())
                    .or_default()
                    .push((
                        path.clone(),
                        sensor(
                            key.clone(),
                            bounded(original),
                            "ACPI thermal zone",
                            "thermal",
                            confidence,
                            now,
                            read_temperature(&path.join("temp")),
                        ),
                    ));
            }
        }
        let mut sensors = BTreeMap::new();
        for (base_id, mut candidates) in candidates_by_identity {
            candidates.sort_by_key(|(path, _)| path.clone());
            if candidates.len() == 1 {
                sensors.insert(base_id, candidates.remove(0).1);
                continue;
            }
            for (path, mut sensor) in candidates {
                let interface_id = interface_identity(&base_id, &path);
                let id = format!("sensor:duplicate:{interface_id}");
                sensor.id = bounded(id.clone());
                sensor.identity_confidence = "low".into();
                sensors.insert(id, sensor);
            }
        }
        let (hwmon, thermal): (Vec<_>, Vec<_>) = sensors
            .into_iter()
            .partition(|(_, sensor)| sensor.provider.starts_with("hwmon:"));
        let mut sensors = BTreeMap::new();
        for index in 0..hwmon.len().max(thermal.len()) {
            for group in [&hwmon, &thermal] {
                if let Some((id, sensor)) = group.get(index) {
                    if sensors.len() == MAX_SENSORS {
                        break;
                    }
                    sensors.insert(id.clone(), sensor.clone());
                }
            }
            if sensors.len() == MAX_SENSORS {
                break;
            }
        }
        let mut readings = Vec::with_capacity(MAX_SENSORS);
        for (id, mut sensor) in sensors {
            if sensor.value.is_some() {
                cache_success(&mut self.last_successful, id, now, observed_at);
            } else if let Some(cached) = self.last_successful.get_mut(&id) {
                cached.last_seen = observed_at;
                sensor.last_successful_at_ms = Some(cached.collected_at_ms);
            }
            readings.push(sensor);
        }
        readings
    }
}

fn cache_success(
    cache: &mut BTreeMap<String, LastSuccess>,
    id: String,
    collected_at_ms: u64,
    observed_at: Instant,
) {
    if !cache.contains_key(&id) && cache.len() >= MAX_SENSORS {
        if let Some(oldest) = cache
            .iter()
            .min_by_key(|(id, entry)| (entry.last_seen, id.as_str()))
            .map(|(id, _)| id.clone())
        {
            cache.remove(&oldest);
        }
    }
    cache.insert(
        id,
        LastSuccess {
            collected_at_ms,
            last_seen: observed_at,
        },
    );
}

fn sensor(
    id: String,
    label: String,
    provider_name: &str,
    provider: &str,
    identity_confidence: &str,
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
        identity_confidence: identity_confidence.into(),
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

fn stable_identity(identity: String) -> String {
    if identity.len() <= 128 {
        return identity;
    }
    let digest = Sha256::digest(identity.as_bytes());
    format!(
        "sensor:{}",
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

fn device_identity(path: &Path, class: &str) -> (String, &'static str) {
    let device = fs::canonicalize(path.join("device"));
    let (identity_path, confidence) = match device {
        Ok(device) => (device, "medium"),
        Err(_) => (
            fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
            "low",
        ),
    };
    let digest = Sha256::digest(identity_path.as_os_str().as_encoded_bytes());
    let hex = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    (format!("{class}:{}", &hex[..32]), confidence)
}

fn interface_identity(base_id: &str, path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let digest =
        Sha256::digest([base_id.as_bytes(), canonical.as_os_str().as_encoded_bytes()].concat());
    digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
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
        assert!(sensors.windows(2).all(|pair| pair[0].id <= pair[1].id));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn device_identity_survives_class_renumbering_and_separates_duplicate_labels() {
        let root = fixture();
        let hwmon_root = root.join("hwmon");
        let devices = root.join("devices");
        fs::create_dir_all(&hwmon_root).unwrap();
        fs::create_dir_all(devices.join("a")).unwrap();
        fs::create_dir_all(devices.join("b")).unwrap();
        for (name, target, value) in [("hwmon0", "a", "41000"), ("hwmon1", "b", "42000")] {
            let device = hwmon_root.join(name);
            fs::create_dir_all(&device).unwrap();
            std::os::unix::fs::symlink(devices.join(target), device.join("device")).unwrap();
            fs::write(device.join("name"), "fixture_driver\n").unwrap();
            fs::write(device.join("temp1_input"), format!("{value}\n")).unwrap();
            fs::write(device.join("temp1_label"), "Package\n").unwrap();
        }
        let mut provider = ThermalSensorProvider::new(&hwmon_root, root.join("thermal"));
        let first = provider.read_sensors();
        assert_eq!(first.len(), 2);
        assert_ne!(first[0].id, first[1].id);
        assert!(first
            .iter()
            .all(|sensor| sensor.identity_confidence == "medium"));
        fs::rename(hwmon_root.join("hwmon0"), hwmon_root.join("hwmon8")).unwrap();
        fs::rename(hwmon_root.join("hwmon1"), hwmon_root.join("hwmon9")).unwrap();
        let renumbered = provider.read_sensors();
        assert_eq!(
            first.iter().map(|sensor| &sensor.id).collect::<Vec<_>>(),
            renumbered
                .iter()
                .map(|sensor| &sensor.id)
                .collect::<Vec<_>>()
        );
        assert!(renumbered.iter().all(|sensor| sensor.id.len() < 128));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn shared_device_interfaces_with_duplicate_channels_are_not_silently_merged() {
        let root = fixture();
        let hwmon_root = root.join("hwmon");
        let device = root.join("devices/shared");
        fs::create_dir_all(&device).unwrap();
        for (index, label, value) in [(0, "first", 41000), (1, "second", 52000)] {
            let interface = hwmon_root.join(format!("hwmon{index}"));
            fs::create_dir_all(&interface).unwrap();
            std::os::unix::fs::symlink(&device, interface.join("device")).unwrap();
            fs::write(interface.join("name"), "shared_chip\n").unwrap();
            fs::write(interface.join("temp1_label"), format!("{label}\n")).unwrap();
            fs::write(interface.join("temp1_input"), format!("{value}\n")).unwrap();
        }
        let sensors = ThermalSensorProvider::new(&hwmon_root, root.join("missing")).read_sensors();
        assert_eq!(sensors.len(), 2);
        assert_ne!(sensors[0].id, sensors[1].id);
        assert!(sensors.iter().all(|sensor| sensor.id.len() <= 128));
        let mut values = sensors
            .iter()
            .filter_map(|sensor| sensor.value)
            .collect::<Vec<_>>();
        values.sort_by(f32::total_cmp);
        assert_eq!(values, vec![41.0, 52.0]);
        assert!(sensors
            .iter()
            .all(|sensor| sensor.identity_confidence == "low"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn inventory_limit_keeps_acpi_candidates_when_hwmon_is_large() {
        let root = fixture();
        let hwmon = root.join("hwmon/hwmon0");
        let zone = root.join("thermal/thermal_zone0");
        fs::create_dir_all(&hwmon).unwrap();
        fs::create_dir_all(&zone).unwrap();
        fs::write(hwmon.join("name"), "fixture\n").unwrap();
        for channel in 1..=MAX_SENSORS + 10 {
            fs::write(hwmon.join(format!("temp{channel}_input")), "40000\n").unwrap();
        }
        fs::write(zone.join("type"), "unmapped-zone\n").unwrap();
        fs::write(zone.join("temp"), "50000\n").unwrap();
        let sensors =
            ThermalSensorProvider::new(root.join("hwmon"), root.join("thermal")).read_sensors();
        assert_eq!(sensors.len(), MAX_SENSORS);
        assert!(sensors
            .iter()
            .any(|sensor| sensor.provider == "thermal:ACPI thermal zone"));
        assert!(sensors.iter().all(|sensor| sensor.id.len() <= 128));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn long_sensor_identities_are_bounded_without_prefix_collisions() {
        let first = stable_identity(format!("hwmon:{}", "a".repeat(200)));
        let second = stable_identity(format!("hwmon:{}", "a".repeat(199) + "b"));
        assert!(first.len() <= 128);
        assert!(second.len() <= 128);
        assert_ne!(first, second);
    }

    #[test]
    fn failed_read_keeps_last_success_without_reusing_old_value() {
        let root = fixture();
        let device = root.join("hwmon/hwmon0");
        fs::create_dir_all(&device).unwrap();
        fs::write(device.join("name"), "fixture\n").unwrap();
        fs::write(device.join("temp1_input"), "42000\n").unwrap();
        let mut provider = ThermalSensorProvider::new(root.join("hwmon"), root.join("missing"));
        let first = provider.read_sensors();
        let success = first[0].last_successful_at_ms;
        fs::write(device.join("temp1_input"), "invalid\n").unwrap();
        let second = provider.read_sensors();
        assert_eq!(second[0].value, None);
        assert_eq!(second[0].availability, "malformed");
        assert_eq!(second[0].last_successful_at_ms, success);
        let third = provider.read_sensors();
        assert_eq!(third[0].value, None);
        assert_eq!(third[0].last_successful_at_ms, success);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn last_success_survives_brief_disappearance_without_reusing_value() {
        let root = fixture();
        let hwmon_root = root.join("hwmon");
        let device = hwmon_root.join("hwmon0");
        fs::create_dir_all(&device).unwrap();
        fs::write(device.join("name"), "fixture\n").unwrap();
        fs::write(device.join("temp1_input"), "42000\n").unwrap();
        let mut provider = ThermalSensorProvider::new(&hwmon_root, root.join("missing"));
        let first = provider.read_sensors();
        let success = first[0].last_successful_at_ms;
        fs::remove_file(device.join("temp1_input")).unwrap();
        assert!(provider.read_sensors().is_empty());
        fs::write(device.join("temp1_input"), "invalid\n").unwrap();
        let reappeared = provider.read_sensors();
        assert_eq!(reappeared[0].value, None);
        assert_eq!(reappeared[0].last_successful_at_ms, success);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn last_success_cache_is_bounded_and_expires_absent_identities() {
        let now = Instant::now();
        let mut cache = BTreeMap::new();
        for index in 0..=MAX_SENSORS {
            cache_success(&mut cache, format!("fixture:{index:03}"), index as u64, now);
        }
        assert_eq!(cache.len(), MAX_SENSORS);
        assert!(!cache.contains_key("fixture:000"));

        let root = fixture();
        let mut provider =
            ThermalSensorProvider::new(root.join("missing-hwmon"), root.join("missing-thermal"));
        provider.last_successful.insert(
            "gone".into(),
            LastSuccess {
                collected_at_ms: 1,
                last_seen: now - LAST_SUCCESS_RETENTION - Duration::from_secs(1),
            },
        );
        assert!(provider.read_sensors().is_empty());
        assert!(provider.last_successful.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn missing_device_link_is_limited_confidence_and_identifier_is_bounded() {
        let root = fixture();
        let device = root.join("hwmon/hwmon0");
        fs::create_dir_all(&device).unwrap();
        fs::write(device.join("name"), "driver-name-that-is-long\n").unwrap();
        fs::write(device.join("temp1_input"), "39000\n").unwrap();
        let sensors =
            ThermalSensorProvider::new(root.join("hwmon"), root.join("missing")).read_sensors();
        assert_eq!(sensors[0].identity_confidence, "low");
        assert!(sensors[0].id.len() <= 128);
        assert!(!sensors[0].id.contains(root.to_string_lossy().as_ref()));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn acpi_zone_renumbering_uses_its_device_relationship() {
        let root = fixture();
        let zones = root.join("thermal");
        let device = root.join("devices/platform/thermal");
        fs::create_dir_all(&device).unwrap();
        let zone = zones.join("thermal_zone0");
        fs::create_dir_all(&zone).unwrap();
        std::os::unix::fs::symlink(&device, zone.join("device")).unwrap();
        fs::write(zone.join("type"), "board_temp\n").unwrap();
        fs::write(zone.join("temp"), "44000\n").unwrap();
        let mut provider = ThermalSensorProvider::new(root.join("missing"), &zones);
        let first = provider.read_sensors();
        fs::rename(&zone, zones.join("thermal_zone7")).unwrap();
        let second = provider.read_sensors();
        assert_eq!(first[0].id, second[0].id);
        assert_eq!(first[0].identity_confidence, "medium");
        let _ = fs::remove_dir_all(root);
    }
}
