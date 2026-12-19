//! Bounded, in-memory thermal telemetry history. No hardware I/O or clock access.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

pub const MAX_SENSORS: usize = 16;
pub const MAX_SAMPLES_PER_SENSOR: usize = 3_600;
pub const MAX_TRANSMITTED_SENSORS: usize = 8;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThermalHistoryMetric {
    #[default]
    TemperatureCelsius,
    FanRpm,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct HistoryPoint {
    pub timestamp_ms: u64,
    pub value: Option<f32>,
    #[serde(default)]
    pub break_before: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct HistoryStats {
    pub minimum: Option<f32>,
    pub maximum: Option<f32>,
    pub average: Option<f32>,
    pub sample_count: usize,
    pub unavailable_count: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ThermalHistory {
    sensors: BTreeMap<String, SensorHistory>,
}

#[derive(Clone, Debug, Default)]
struct SensorHistory {
    points: VecDeque<HistoryPoint>,
    stats: HistoryStats,
    total: f64,
    last_seen_ms: u64,
    metric: ThermalHistoryMetric,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ThermalHistorySnapshot {
    pub sensor_id: String,
    #[serde(default)]
    pub metric: ThermalHistoryMetric,
    pub points: Vec<HistoryPoint>,
    pub stats: HistoryStats,
    pub windows: Vec<ThermalHistoryWindow>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ThermalHistoryWindow {
    pub range_seconds: u64,
    #[serde(default)]
    pub stats: HistoryStats,
    pub points: Vec<HistoryPoint>,
}

impl ThermalHistory {
    pub fn push(&mut self, sensor_id: &str, timestamp_ms: u64, value: Option<f32>) -> bool {
        self.push_metric(
            sensor_id,
            timestamp_ms,
            value,
            ThermalHistoryMetric::TemperatureCelsius,
        )
    }

    pub fn push_fan_rpm(&mut self, sensor_id: &str, timestamp_ms: u64, value: Option<u32>) -> bool {
        self.push_metric(
            sensor_id,
            timestamp_ms,
            value.map(|rpm| rpm as f32),
            ThermalHistoryMetric::FanRpm,
        )
    }

    fn push_metric(
        &mut self,
        sensor_id: &str,
        timestamp_ms: u64,
        value: Option<f32>,
        metric: ThermalHistoryMetric,
    ) -> bool {
        if !valid_id(sensor_id) || value.is_some_and(|v| !v.is_finite()) {
            return false;
        }
        if !self.sensors.contains_key(sensor_id) && self.sensors.len() >= MAX_SENSORS {
            let evict = self
                .sensors
                .iter()
                .filter(|(id, _)| !is_primary(id))
                .min_by_key(|(_, sensor)| sensor.last_seen_ms)
                .map(|(id, sensor)| (id.clone(), sensor.last_seen_ms));
            let Some((id, last_seen_ms)) = evict else {
                return false;
            };
            if is_primary(sensor_id) || timestamp_ms.saturating_sub(last_seen_ms) > 3_600_000 {
                self.sensors.remove(&id);
            } else {
                return false;
            }
        }
        let sensor = self.sensors.entry(sensor_id.to_owned()).or_default();
        if !sensor.points.is_empty() && sensor.metric != metric {
            return false;
        }
        sensor.metric = metric;
        sensor.last_seen_ms = timestamp_ms;
        if sensor
            .points
            .back()
            .is_some_and(|last| timestamp_ms == last.timestamp_ms)
        {
            return false;
        }
        if sensor
            .points
            .back()
            .is_some_and(|last| timestamp_ms < last.timestamp_ms)
        {
            sensor.points.clear();
            sensor.stats = HistoryStats::default();
            sensor.total = 0.0;
        }
        if sensor.points.len() == MAX_SAMPLES_PER_SENSOR {
            sensor.points.pop_front();
        }
        sensor.points.push_back(HistoryPoint {
            timestamp_ms,
            value,
            break_before: false,
        });
        if let Some(value) = value {
            sensor.stats.minimum = Some(sensor.stats.minimum.map_or(value, |v| v.min(value)));
            sensor.stats.maximum = Some(sensor.stats.maximum.map_or(value, |v| v.max(value)));
            sensor.total += f64::from(value);
            sensor.stats.sample_count += 1;
            sensor.stats.average = Some((sensor.total / sensor.stats.sample_count as f64) as f32);
        } else {
            sensor.stats.unavailable_count += 1;
        }
        true
    }

    pub fn samples(&self, sensor_id: &str) -> Option<&VecDeque<HistoryPoint>> {
        self.sensors.get(sensor_id).map(|sensor| &sensor.points)
    }

    pub fn push_gap_if_needed(&mut self, sensor_id: &str, timestamp_ms: u64) {
        let metric = self.sensors.get(sensor_id).map(|sensor| sensor.metric);
        if self
            .samples(sensor_id)
            .and_then(|points| points.back())
            .is_some_and(|point| point.value.is_some())
        {
            self.push_metric(sensor_id, timestamp_ms, None, metric.unwrap_or_default());
        }
    }

    pub fn remove(&mut self, sensor_id: &str) {
        self.sensors.remove(sensor_id);
    }

    pub fn sensor_ids(&self) -> impl Iterator<Item = &str> {
        self.sensors.keys().map(String::as_str)
    }

    pub fn snapshot(&self, sensor_id: &str, limit: usize) -> Option<ThermalHistorySnapshot> {
        self.samples(sensor_id)?;
        Some(ThermalHistorySnapshot {
            sensor_id: sensor_id.to_owned(),
            metric: self.sensors.get(sensor_id)?.metric,
            points: self.downsample(sensor_id, limit),
            stats: self.stats(sensor_id),
            windows: Vec::new(),
        })
    }

    pub fn snapshot_windows(
        &self,
        sensor_id: &str,
        now_ms: u64,
        limit: usize,
        ranges_seconds: &[u64],
    ) -> Option<(ThermalHistorySnapshot, Vec<ThermalHistoryWindow>)> {
        let samples = self.samples(sensor_id)?;
        let snapshot = self.snapshot(sensor_id, limit)?;
        let windows = ranges_seconds
            .iter()
            .map(|&range_seconds| {
                let start = now_ms.saturating_sub(range_seconds.saturating_mul(1_000));
                let points = samples
                    .iter()
                    .copied()
                    .filter(|point| point.timestamp_ms >= start && point.timestamp_ms <= now_ms)
                    .collect::<Vec<_>>();
                let stats = stats_for_points(&points);
                let points = downsample_points(&points, limit);
                ThermalHistoryWindow {
                    range_seconds,
                    stats,
                    points,
                }
            })
            .collect();
        Some((snapshot, windows))
    }

    pub fn stats(&self, sensor_id: &str) -> HistoryStats {
        self.sensors
            .get(sensor_id)
            .map(|sensor| sensor.stats)
            .unwrap_or_default()
    }

    /// Reduce to at most `limit` points, preserving each bucket's minimum and maximum.
    pub fn downsample(&self, sensor_id: &str, limit: usize) -> Vec<HistoryPoint> {
        let Some(samples) = self.samples(sensor_id) else {
            return Vec::new();
        };
        downsample_points(&samples.iter().copied().collect::<Vec<_>>(), limit)
    }
}

fn stats_for_points(points: &[HistoryPoint]) -> HistoryStats {
    let mut stats = HistoryStats::default();
    let mut total = 0.0_f64;
    for value in points
        .iter()
        .filter_map(|point| point.value.filter(|value| value.is_finite()))
    {
        stats.minimum = Some(stats.minimum.map_or(value, |minimum| minimum.min(value)));
        stats.maximum = Some(stats.maximum.map_or(value, |maximum| maximum.max(value)));
        total += f64::from(value);
        stats.sample_count += 1;
    }
    stats.unavailable_count = points.len().saturating_sub(stats.sample_count);
    stats.average = (stats.sample_count > 0).then_some((total / stats.sample_count as f64) as f32);
    stats
}

fn downsample_points(samples: &[HistoryPoint], limit: usize) -> Vec<HistoryPoint> {
    if limit == 0 {
        return Vec::new();
    }
    if samples.len() <= limit {
        return samples.to_vec();
    }
    if limit == 1 {
        return vec![samples[samples.len() - 1]];
    }

    let mut indexes = vec![0, samples.len() - 1];
    let mut extrema = samples
        .iter()
        .enumerate()
        .filter_map(|(index, point)| point.value.map(|value| (index, value)))
        .collect::<Vec<_>>();
    extrema.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mean = extrema
        .iter()
        .map(|(_, value)| f64::from(*value))
        .sum::<f64>()
        / extrema.len().max(1) as f64;
    extrema.sort_by(|a, b| {
        (f64::from(b.1) - mean)
            .abs()
            .total_cmp(&(f64::from(a.1) - mean).abs())
    });
    for (index, _) in extrema {
        if indexes.len() == limit {
            break;
        }
        indexes.push(index);
    }
    let mut bucket = 0;
    while indexes.len() < limit {
        let index = bucket * samples.len() / limit;
        if index >= samples.len() {
            break;
        }
        indexes.push(index);
        bucket += 1;
    }
    indexes.sort_unstable();
    indexes.dedup();
    while indexes.len() > limit {
        indexes.remove(indexes.len() - 2);
    }
    let mut previous = 0;
    indexes
        .into_iter()
        .enumerate()
        .map(|(position, index)| {
            let mut point = samples[index];
            point.break_before = position > 0
                && samples[previous + 1..=index]
                    .iter()
                    .any(|sample| sample.value.is_none() || sample.break_before);
            previous = index;
            point
        })
        .collect()
}

fn is_primary(id: &str) -> bool {
    matches!(id, "cpu.package" | "gpu.core")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_and_stats_preserve_missing_points() {
        let mut history = ThermalHistory::default();
        assert_eq!(history.stats("missing"), HistoryStats::default());
        assert!(history.push("cpu", 1, Some(40.0)));
        assert!(history.push("cpu", 2, None));
        assert!(history.push("cpu", 3, Some(60.0)));
        assert_eq!(
            history.stats("cpu"),
            HistoryStats {
                minimum: Some(40.0),
                maximum: Some(60.0),
                average: Some(50.0),
                sample_count: 2,
                unavailable_count: 1,
            }
        );
        for i in 0..MAX_SAMPLES_PER_SENSOR + 1 {
            history.push("bounded", i as u64, Some(i as f32));
        }
        assert_eq!(
            history.samples("bounded").unwrap().len(),
            MAX_SAMPLES_PER_SENSOR
        );
        assert!(!history.push("", 0, Some(1.0)));
        assert!(!history.push("nan", 0, Some(f32::NAN)));
    }

    #[test]
    fn rpm_history_keeps_zero_as_data_and_marks_missing_intervals() {
        let mut history = ThermalHistory::default();
        let id = "fan.rpm.asus-wmi:cpu";
        assert!(history.push_fan_rpm(id, 10, Some(0)));
        history.push_gap_if_needed(id, 20);
        assert!(history.push_fan_rpm(id, 30, Some(1200)));
        let snapshot = history.snapshot(id, 20).unwrap();
        assert_eq!(snapshot.metric, ThermalHistoryMetric::FanRpm);
        assert_eq!(snapshot.stats.minimum, Some(0.0));
        assert_eq!(snapshot.stats.maximum, Some(1200.0));
        assert_eq!(snapshot.stats.sample_count, 2);
        assert_eq!(snapshot.stats.unavailable_count, 1);
        assert!(snapshot.points[1].value.is_none());
    }

    #[test]
    fn duplicate_timestamps_are_rejected_without_reordering_samples() {
        let mut history = ThermalHistory::default();
        assert!(history.push("cpu.package", 10, Some(40.0)));
        assert!(!history.push("cpu.package", 10, Some(90.0)));
        assert!(history.push("cpu.package", 11, Some(41.0)));
        let samples = history.samples("cpu.package").unwrap();
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0].value, Some(40.0));
        assert_eq!(samples[1].value, Some(41.0));
    }

    #[test]
    fn sensor_cap_and_peak_downsampling() {
        let mut history = ThermalHistory::default();
        for i in 0..MAX_SENSORS {
            assert!(history.push(&format!("s{i}"), 0, None));
        }
        assert!(!history.push("overflow", 0, None));
        let mut history = ThermalHistory::default();
        for i in 0..100 {
            history.push("cpu", i, Some(if i == 51 { 999.0 } else { i as f32 }));
        }
        let reduced = history.downsample("cpu", 10);
        assert!(reduced.len() <= 10);
        assert!(reduced.iter().any(|p| p.value == Some(999.0)));
        assert!(history.downsample("cpu", 0).is_empty());
    }

    #[test]
    fn essential_cpu_gpu_series_are_admitted_and_optional_series_retire() {
        let mut history = ThermalHistory::default();
        for index in 0..MAX_SENSORS {
            assert!(history.push(&format!("optional-{index:02}"), 100, Some(30.0)));
        }
        assert!(history.push("cpu.package", 200, Some(50.0)));
        assert!(history.push("gpu.core", 300, Some(60.0)));
        assert!(history.samples("cpu.package").is_some());
        assert!(history.samples("gpu.core").is_some());
        assert_eq!(history.sensor_ids().count(), MAX_SENSORS);
        assert!(history.push("new-optional", 3_600_301, Some(40.0)));
        assert!(history.samples("new-optional").is_some());
        assert!(history.samples("cpu.package").is_some());
        assert!(history.samples("gpu.core").is_some());
    }

    #[test]
    fn downsampling_preserves_gaps_and_bucket_extrema_within_limit() {
        let mut history = ThermalHistory::default();
        for i in 0..60 {
            history.push(
                "cpu",
                i,
                if i % 4 == 0 {
                    None
                } else {
                    Some(if i == 17 { 999.0 } else { i as f32 })
                },
            );
        }
        let reduced = history.downsample("cpu", 12);
        assert!(reduced.len() <= 12);
        assert!(reduced.iter().any(|p| p.value.is_none()));
        assert!(reduced.iter().any(|p| p.value == Some(999.0)));
    }

    #[test]
    fn timestamp_regression_starts_a_fresh_session_for_sensor() {
        let mut history = ThermalHistory::default();
        history.push("cpu", 100, Some(99.0));
        history.push("cpu", 10, Some(20.0));
        assert_eq!(history.samples("cpu").unwrap().as_slices().0.len(), 1);
        assert_eq!(history.stats("cpu").maximum, Some(20.0));
    }

    #[test]
    fn two_point_downsample_respects_limit_and_snapshot_includes_stats() {
        let mut history = ThermalHistory::default();
        for (i, value) in [Some(1.0), None, Some(99.0), Some(3.0)]
            .into_iter()
            .enumerate()
        {
            history.push("cpu", i as u64, value);
        }
        let reduced = history.downsample("cpu", 2);
        assert_eq!(reduced.len(), 2);
        let snapshot = history.snapshot("cpu", 2).unwrap();
        assert_eq!(snapshot.points, reduced);
        assert_eq!(snapshot.stats.maximum, Some(99.0));
        assert!(history.snapshot("missing", 10).is_none());
    }

    #[test]
    fn cumulative_stats_survive_ring_eviction() {
        let mut history = ThermalHistory::default();
        for i in 0..=MAX_SAMPLES_PER_SENSOR {
            let value = if i == 0 {
                -10.0
            } else if i == MAX_SAMPLES_PER_SENSOR {
                100.0
            } else {
                1.0
            };
            history.push("cpu", i as u64, Some(value));
        }
        let stats = history.stats("cpu");
        assert_eq!(
            history.samples("cpu").unwrap().len(),
            MAX_SAMPLES_PER_SENSOR
        );
        assert_eq!(stats.minimum, Some(-10.0));
        assert_eq!(stats.maximum, Some(100.0));
        assert_eq!(stats.sample_count, MAX_SAMPLES_PER_SENSOR + 1);
    }

    #[test]
    fn range_windows_filter_by_time_preserve_gaps_and_obey_point_limit() {
        let mut history = ThermalHistory::default();
        for second in 0..=360 {
            let timestamp_ms = second * 10_000;
            history.push(
                "cpu",
                timestamp_ms,
                (second != 359).then_some(second as f32),
            );
        }
        let (snapshot, windows) = history
            .snapshot_windows("cpu", 3_600_000, 12, &[60, 300, 3_600])
            .unwrap();
        assert_eq!(snapshot.stats.sample_count, 360);
        assert_eq!(windows[0].points.len(), 7);
        assert_eq!(windows[0].points.last().unwrap().value, Some(360.0));
        assert_eq!(windows[0].stats.minimum, Some(354.0));
        assert_eq!(windows[0].stats.maximum, Some(360.0));
        assert_eq!(windows[0].stats.sample_count, 6);
        assert_eq!(windows[0].stats.unavailable_count, 1);
        assert!(windows[1].points.len() <= 12);
        assert!(windows[2].points.len() <= 12);
        assert!(windows[1].points.iter().any(|point| point.break_before));
    }

    #[test]
    fn downsample_respects_all_limits_and_marks_every_retained_gap_boundary() {
        for len in 0..=96 {
            let samples = (0..len)
                .map(|index| HistoryPoint {
                    timestamp_ms: (index / 2) as u64,
                    value: (index % 11 != 3).then_some((index as f32) - 40.0),
                    break_before: false,
                })
                .collect::<Vec<_>>();
            for limit in 0..=31 {
                let points = downsample_points(&samples, limit);
                assert!(points.len() <= limit, "len={len}, limit={limit}");
                assert!(points
                    .windows(2)
                    .all(|pair| pair[0].timestamp_ms <= pair[1].timestamp_ms));
                let mut previous_source_index = None;
                let mut previous_value = None;
                for point in &points {
                    let source_index = samples
                        .iter()
                        .position(|source| {
                            source.timestamp_ms == point.timestamp_ms && source.value == point.value
                        })
                        .unwrap();
                    if let Some(previous) = previous_source_index {
                        let has_gap = samples[previous + 1..=source_index]
                            .iter()
                            .any(|sample| sample.value.is_none());
                        if has_gap && previous_value.is_some() && point.value.is_some() {
                            assert!(point.break_before);
                        }
                    }
                    previous_source_index = Some(source_index);
                    previous_value = point.value;
                }
            }
        }
    }

    #[test]
    fn downsample_preserves_explicit_break_markers_between_samples() {
        let samples = vec![
            HistoryPoint {
                timestamp_ms: 1,
                value: Some(40.0),
                break_before: false,
            },
            HistoryPoint {
                timestamp_ms: 2,
                value: Some(80.0),
                break_before: true,
            },
            HistoryPoint {
                timestamp_ms: 3,
                value: Some(50.0),
                break_before: false,
            },
        ];
        let points = downsample_points(&samples, 2);
        assert!(points[1].break_before);
    }

    #[test]
    fn empty_and_all_unavailable_inputs_are_bounded_without_panics() {
        assert!(downsample_points(&[], 10).is_empty());
        let missing = (0..30)
            .map(|index| HistoryPoint {
                timestamp_ms: (index / 2) as u64,
                value: None,
                break_before: false,
            })
            .collect::<Vec<_>>();
        for limit in 0..=9 {
            let points = downsample_points(&missing, limit);
            assert!(points.len() <= limit);
            assert!(points.iter().all(|point| point.value.is_none()));
        }
    }
}
