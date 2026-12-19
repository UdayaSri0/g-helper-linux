use std::fs;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rog_core::{ThermalHistory, MAX_SAMPLES_PER_SENSOR, MAX_SENSORS};
use rog_providers::thermal_sensors::ThermalSensorProvider;

const RANGES: &[u64] = &[60, 300, 900, 3_600];

fn main() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "rog-thermal-bench-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    let hwmon_root = root.join("hwmon");
    let device_root = root.join("devices");
    fs::create_dir_all(&hwmon_root)?;
    fs::create_dir_all(&device_root)?;
    for index in 0..128 {
        let device = hwmon_root.join(format!("hwmon{index}"));
        let target = device_root.join(format!("device{index}"));
        fs::create_dir_all(&device)?;
        fs::create_dir_all(&target)?;
        std::os::unix::fs::symlink(target, device.join("device"))?;
        fs::write(device.join("name"), "thermal_fixture\n")?;
        fs::write(device.join("temp1_label"), format!("fixture-{index}\n"))?;
        fs::write(device.join("temp1_input"), format!("{}\n", 40_000 + index))?;
    }
    let mut provider = ThermalSensorProvider::new(&hwmon_root, root.join("thermal"));
    for _ in 0..5 {
        std::hint::black_box(provider.read_sensors());
    }
    let start = Instant::now();
    for _ in 0..100 {
        std::hint::black_box(provider.read_sensors());
    }
    let inventory = start.elapsed() / 100;

    let rss_before_history_kib = rss_kib();
    let mut history = ThermalHistory::default();
    let ids = (0..MAX_SENSORS)
        .map(|index| format!("fixture-{index:02}"))
        .collect::<Vec<_>>();
    for tick in 0..MAX_SAMPLES_PER_SENSOR {
        for (index, id) in ids.iter().enumerate() {
            history.push(id, tick as u64 * 1_000, Some(40.0 + index as f32));
        }
    }
    let rss_after_history_kib = rss_kib();
    let update_start = Instant::now();
    for tick in 0..1_000 {
        for (index, id) in ids.iter().enumerate() {
            history.push(
                id,
                (MAX_SAMPLES_PER_SENSOR as u64 + tick) * 1_000,
                Some(45.0 + index as f32),
            );
        }
    }
    let history_update = update_start.elapsed() / 1_000;

    let snapshot_start = Instant::now();
    for _ in 0..100 {
        for id in ids.iter().take(8) {
            std::hint::black_box(history.snapshot_windows(
                id,
                (MAX_SAMPLES_PER_SENSOR as u64 + 999) * 1_000,
                60,
                RANGES,
            ));
        }
    }
    let snapshot = snapshot_start.elapsed() / 800;
    println!("fixture inventory scan (128 sensors): {inventory:?} mean");
    println!("history update (16 series): {history_update:?} mean per daemon tick");
    println!("four range windows/downsampling (8 series): {snapshot:?} mean per series");
    println!("fixture history retained: {MAX_SENSORS} × {MAX_SAMPLES_PER_SENSOR} points");
    println!(
        "fixture process RSS change after filling history: {} KiB",
        rss_after_history_kib.saturating_sub(rss_before_history_kib)
    );
    println!("UI rendering, D-Bus serialization/transport, and session daemon RSS are not measured by this harness");
    fs::remove_dir_all(root)?;
    Ok(())
}

fn rss_kib() -> u64 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find(|line| line.starts_with("VmRSS:"))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or_default()
}
