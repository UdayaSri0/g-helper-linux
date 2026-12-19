use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::TelemetrySnapshot;

const MAX_EVENTS: usize = 128;
const TREND_DELTA_C: f32 = 5.0;
const TREND_INTERVAL_MS: u64 = 60_000;
const MIN_TREND_SAMPLES: usize = 3;
const MIN_TREND_SPAN_MS: u64 = 30_000;
const STATE_RETENTION_MS: u64 = 3_600_000;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ThermalDiagnosticEvent {
    pub timestamp_ms: u64,
    pub source: String,
    pub severity: String,
    pub evidence: String,
    pub explanation: String,
    pub limitations: String,
}

#[derive(Clone, Debug, Default)]
pub struct ThermalDiagnosticEngine {
    events: VecDeque<ThermalDiagnosticEvent>,
    sensor_states: BTreeMap<String, (String, u64)>,
    fan_states: BTreeMap<String, (String, u64)>,
    last_trend_event_ms: BTreeMap<String, u64>,
}

impl ThermalDiagnosticEngine {
    pub fn observe(
        &mut self,
        telemetry: &TelemetrySnapshot,
        timestamp_ms: u64,
        resumed: bool,
    ) -> &VecDeque<ThermalDiagnosticEvent> {
        if resumed {
            self.push(event(
                timestamp_ms,
                "system".into(),
                "information",
                "daemon observed a boottime/monotonic resume gap",
                "Telemetry collection resumed after system suspend.",
                "No thermal samples are inferred for the suspended interval.",
            ));
        }
        let current_sensors = telemetry
            .thermal_sensors
            .iter()
            .take(128)
            .map(|sensor| sensor.id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        self.sensor_states
            .retain(|_, (_, seen)| timestamp_ms.saturating_sub(*seen) <= STATE_RETENTION_MS);
        let disappeared_sensors = self
            .sensor_states
            .iter()
            .filter(|(id, (state, _))| {
                state != "disconnected" && !current_sensors.contains(id.as_str())
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in disappeared_sensors {
            if let Some((state, _)) = self.sensor_states.get_mut(&id) {
                *state = "disconnected".into();
            }
            self.push(event(
                timestamp_ms,
                id,
                "notice",
                "sensor identity is absent from the current inventory",
                "A previously observed thermal sensor disappeared.",
                "A missing inventory row does not establish device failure.",
            ));
        }
        for sensor in telemetry.thermal_sensors.iter().take(128) {
            let previous = self
                .sensor_states
                .insert(
                    sensor.id.clone(),
                    (sensor.availability.clone(), timestamp_ms),
                )
                .map(|(state, _)| state);
            if previous.as_deref() == Some("disconnected") {
                self.push(event(
                    timestamp_ms,
                    sensor.id.clone(),
                    "information",
                    format!("availability={}", sensor.availability),
                    "A previously missing thermal sensor identity reappeared.",
                    "Identity confidence and source sample age still apply.",
                ));
            } else if sensor.availability != "available"
                && previous.as_deref() != Some(&sensor.availability)
            {
                self.push(event(
                    timestamp_ms,
                    sensor.id.clone(),
                    "notice",
                    format!("availability={}", sensor.availability),
                    format!("{} is currently unavailable.", sensor.original_label),
                    sensor
                        .diagnostic_reason
                        .clone()
                        .unwrap_or_else(|| "Hardware sample age is unknown.".into()),
                ));
            } else if sensor.availability == "available"
                && previous
                    .as_deref()
                    .is_some_and(|state| state != "available")
            {
                self.push(event(
                    timestamp_ms,
                    sensor.id.clone(),
                    "information",
                    "availability=available",
                    format!("{} telemetry is reporting again.", sensor.original_label),
                    "A successful collection does not establish hardware source sample age.",
                ));
            }
        }
        trim_states(&mut self.sensor_states, &current_sensors);
        let current_fans = telemetry
            .fan_rows
            .iter()
            .take(128)
            .map(|fan| fan.stable_id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        self.fan_states
            .retain(|_, (_, seen)| timestamp_ms.saturating_sub(*seen) <= STATE_RETENTION_MS);
        let disappeared_fans = self
            .fan_states
            .iter()
            .filter(|(id, (state, _))| {
                state != "disconnected" && !current_fans.contains(id.as_str())
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in disappeared_fans {
            if let Some((state, _)) = self.fan_states.get_mut(&id) {
                *state = "disconnected".into();
            }
            self.push(event(
                timestamp_ms,
                id,
                "notice",
                "fan endpoint identity is absent from current telemetry",
                "A previously observed fan RPM endpoint disappeared.",
                "Endpoint disappearance does not establish physical fan failure.",
            ));
        }
        for fan in telemetry.fan_rows.iter().take(128) {
            let state = if fan.telemetry_available && fan.rpm.is_some() {
                "available"
            } else {
                "unavailable"
            };
            let previous = self
                .fan_states
                .insert(fan.stable_id.clone(), (state.into(), timestamp_ms))
                .map(|(state, _)| state);
            if previous.as_deref() == Some("disconnected") {
                self.push(event(
                    timestamp_ms,
                    fan.stable_id.clone(),
                    "information",
                    format!("telemetry={state}"),
                    format!("{} RPM endpoint reappeared.", fan.display_label),
                    "Reported RPM does not verify physical fan motion.",
                ));
            } else if state == "unavailable" && previous.as_deref() != Some(state) {
                self.push(event(
                    timestamp_ms,
                    fan.stable_id.clone(),
                    "notice",
                    format!("telemetry_reason={}", fan.telemetry_reason),
                    "Fan RPM telemetry is unavailable.",
                    "Zero RPM alone is not classified as fan failure; physical fan motion is not verified.",
                ));
            } else if state == "available" && previous.as_deref() == Some("unavailable") {
                self.push(event(
                    timestamp_ms,
                    fan.stable_id.clone(),
                    "information",
                    "RPM telemetry is reporting again",
                    "Fan RPM telemetry is available again.",
                    "Reported RPM does not verify physical fan motion.",
                ));
            }
        }
        trim_states(&mut self.fan_states, &current_fans);
        for id in ["cpu.package", "gpu.core"] {
            let Some(history) = telemetry
                .thermal_history
                .iter()
                .find(|history| history.sensor_id == id)
            else {
                continue;
            };
            let Some(window) = history
                .windows
                .iter()
                .find(|window| window.range_seconds == 60)
            else {
                continue;
            };
            let mut recent_segment = Vec::new();
            for point in window.points.iter().rev() {
                if point.value.is_none() {
                    break;
                }
                recent_segment.push(point);
                if point.break_before {
                    break;
                }
            }
            if recent_segment.len() < MIN_TREND_SAMPLES {
                continue;
            }
            let first_point = recent_segment.last().unwrap();
            let last_point = recent_segment.first().unwrap();
            if last_point
                .timestamp_ms
                .saturating_sub(first_point.timestamp_ms)
                < MIN_TREND_SPAN_MS
            {
                continue;
            }
            let (Some(first), Some(last)) = (first_point.value, last_point.value) else {
                continue;
            };
            let delta = last - first;
            let last_emitted = self
                .last_trend_event_ms
                .get(id)
                .copied()
                .unwrap_or_default();
            if delta >= TREND_DELTA_C
                && timestamp_ms.saturating_sub(last_emitted) >= TREND_INTERVAL_MS
            {
                self.last_trend_event_ms
                    .insert(id.into(), timestamp_ms.max(1));
                self.push(event(
                    timestamp_ms,
                    id.into(),
                    "information",
                    format!("temperature increased {delta:.1} °C within the selected 60-second observation window"),
                    "A rising temperature trend was observed.",
                    "This observational trend is not a thermal safety limit or overheating diagnosis.",
                ));
            }
        }
        &self.events
    }

    pub fn events(&self) -> &VecDeque<ThermalDiagnosticEvent> {
        &self.events
    }

    fn push(&mut self, event: ThermalDiagnosticEvent) {
        if self.events.len() == MAX_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
}

fn trim_states(
    states: &mut BTreeMap<String, (String, u64)>,
    current: &std::collections::BTreeSet<&str>,
) {
    while states.len() > 128 {
        let Some(oldest) = states
            .iter()
            .filter(|(id, _)| !current.contains(id.as_str()))
            .min_by_key(|(id, (_, seen))| (*seen, id.as_str()))
            .map(|(id, _)| id.clone())
        else {
            break;
        };
        states.remove(&oldest);
    }
}

fn event(
    timestamp_ms: u64,
    source: String,
    severity: &str,
    evidence: impl Into<String>,
    explanation: impl Into<String>,
    limitations: impl Into<String>,
) -> ThermalDiagnosticEvent {
    ThermalDiagnosticEvent {
        timestamp_ms,
        source,
        severity: severity.into(),
        evidence: evidence.into(),
        explanation: explanation.into(),
        limitations: limitations.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HistoryPoint, HistoryStats, ThermalHistorySnapshot, ThermalHistoryWindow};

    #[test]
    fn availability_events_are_transition_based_and_advisory() {
        let mut engine = ThermalDiagnosticEngine::default();
        let mut telemetry = TelemetrySnapshot::empty_now(1);
        telemetry.thermal_sensors.push(crate::ThermalSensor {
            id: "fixture:thermal".into(),
            original_label: "temp1".into(),
            name: "temp1".into(),
            component: "unknown".into(),
            value: None,
            unit: "°C".into(),
            provider: "fixture".into(),
            collected_at_ms: 1,
            last_successful_at_ms: Some(0),
            hardware_sample_age_ms: None,
            availability: "temporarily_unavailable".into(),
            identity_confidence: "low".into(),
            diagnostic_reason: Some("read failed".into()),
        });
        assert_eq!(engine.observe(&telemetry, 10, false).len(), 1);
        assert_eq!(engine.observe(&telemetry, 20, false).len(), 1);
        telemetry.thermal_sensors[0].availability = "available".into();
        telemetry.thermal_sensors[0].value = Some(50.0);
        assert_eq!(engine.observe(&telemetry, 30, false).len(), 2);
        assert_eq!(engine.events()[0].severity, "notice");
        assert_eq!(engine.events()[1].severity, "information");
    }

    #[test]
    fn reports_observed_trends_without_calling_them_overheating() {
        let mut engine = ThermalDiagnosticEngine::default();
        let mut telemetry = TelemetrySnapshot::empty_now(1);
        telemetry.thermal_history.push(ThermalHistorySnapshot {
            sensor_id: "cpu.package".into(),
            metric: Default::default(),
            points: vec![],
            stats: HistoryStats::default(),
            windows: vec![ThermalHistoryWindow {
                range_seconds: 60,
                stats: Default::default(),
                points: vec![
                    HistoryPoint {
                        timestamp_ms: 0,
                        value: Some(50.0),
                        break_before: false,
                    },
                    HistoryPoint {
                        timestamp_ms: 30_000,
                        value: Some(53.0),
                        break_before: false,
                    },
                    HistoryPoint {
                        timestamp_ms: 60_000,
                        value: Some(56.0),
                        break_before: false,
                    },
                ],
            }],
        });
        let events = engine.observe(&telemetry, 60_000, false);
        assert_eq!(events.len(), 1);
        assert!(events[0].evidence.contains("6.0 °C"));
        assert!(events[0].limitations.contains("not a thermal safety limit"));
    }

    #[test]
    fn trend_requires_three_observations_over_a_minimum_elapsed_interval() {
        let mut engine = ThermalDiagnosticEngine::default();
        let mut telemetry = TelemetrySnapshot::empty_now(1);
        telemetry.thermal_history.push(ThermalHistorySnapshot {
            sensor_id: "cpu.package".into(),
            metric: Default::default(),
            points: vec![],
            stats: HistoryStats::default(),
            windows: vec![ThermalHistoryWindow {
                range_seconds: 60,
                stats: Default::default(),
                points: vec![
                    HistoryPoint {
                        timestamp_ms: 0,
                        value: Some(50.0),
                        break_before: false,
                    },
                    HistoryPoint {
                        timestamp_ms: 60_000,
                        value: Some(56.0),
                        break_before: false,
                    },
                ],
            }],
        });
        assert!(engine.observe(&telemetry, 60_000, false).is_empty());

        telemetry.thermal_history[0].windows[0].points = vec![
            HistoryPoint {
                timestamp_ms: 1,
                value: Some(50.0),
                break_before: false,
            },
            HistoryPoint {
                timestamp_ms: 2,
                value: Some(53.0),
                break_before: false,
            },
            HistoryPoint {
                timestamp_ms: 3,
                value: Some(56.0),
                break_before: false,
            },
        ];
        assert!(engine.observe(&telemetry, 60_001, false).is_empty());
    }

    #[test]
    fn sensor_disappearance_and_reappearance_are_tracked_by_stable_identity() {
        let mut engine = ThermalDiagnosticEngine::default();
        let mut telemetry = TelemetrySnapshot::empty_now(1);
        telemetry.thermal_sensors.push(crate::ThermalSensor {
            id: "sensor:stable-id".into(),
            original_label: "temp1".into(),
            name: "temp1".into(),
            component: "unknown".into(),
            value: Some(50.0),
            unit: "°C".into(),
            provider: "fixture".into(),
            collected_at_ms: 1,
            last_successful_at_ms: Some(1),
            hardware_sample_age_ms: None,
            availability: "available".into(),
            identity_confidence: "medium".into(),
            diagnostic_reason: None,
        });
        engine.observe(&telemetry, 1, false);
        telemetry.thermal_sensors.clear();
        assert_eq!(engine.observe(&telemetry, 2, false).len(), 1);
        assert_eq!(engine.events()[0].source, "sensor:stable-id");
        telemetry.thermal_sensors.push(crate::ThermalSensor {
            id: "sensor:stable-id".into(),
            original_label: "renamed label".into(),
            name: "renamed label".into(),
            component: "unknown".into(),
            value: Some(51.0),
            unit: "°C".into(),
            provider: "fixture".into(),
            collected_at_ms: 3,
            last_successful_at_ms: Some(3),
            hardware_sample_age_ms: None,
            availability: "available".into(),
            identity_confidence: "medium".into(),
            diagnostic_reason: None,
        });
        assert_eq!(engine.observe(&telemetry, 3, false).len(), 2);
        assert!(engine.events()[1].explanation.contains("reappeared"));
    }

    #[test]
    fn fan_diagnostic_state_uses_stable_id_not_duplicate_display_label() {
        let mut engine = ThermalDiagnosticEngine::default();
        let mut telemetry = TelemetrySnapshot::empty_now(1);
        for stable_id in ["fan:one", "fan:two"] {
            telemetry.fan_rows.push(crate::FanTelemetry {
                stable_id: stable_id.into(),
                hwmon_device: String::new(),
                hwmon_path: String::new(),
                input_path: String::new(),
                raw_label: None,
                display_label: "Fan".into(),
                rpm: None,
                source: String::new(),
                sampled_at_ms: 1,
                freshness: "unavailable".into(),
                telemetry_available: false,
                telemetry_reason: "read_error".into(),
            });
        }
        let events = engine.observe(&telemetry, 1, false);
        assert_eq!(events.len(), 2);
        assert_ne!(events[0].source, events[1].source);
    }

    #[test]
    fn does_not_infer_a_trend_across_a_missing_history_interval() {
        let mut engine = ThermalDiagnosticEngine::default();
        let mut telemetry = TelemetrySnapshot::empty_now(1);
        telemetry.thermal_history.push(ThermalHistorySnapshot {
            sensor_id: "cpu.package".into(),
            metric: Default::default(),
            points: vec![],
            stats: HistoryStats::default(),
            windows: vec![ThermalHistoryWindow {
                range_seconds: 60,
                stats: Default::default(),
                points: vec![
                    HistoryPoint {
                        timestamp_ms: 0,
                        value: Some(50.0),
                        break_before: false,
                    },
                    HistoryPoint {
                        timestamp_ms: 30_000,
                        value: Some(55.0),
                        break_before: false,
                    },
                    HistoryPoint {
                        timestamp_ms: 60_000,
                        value: Some(60.0),
                        break_before: false,
                    },
                    HistoryPoint {
                        timestamp_ms: 60_001,
                        value: Some(61.0),
                        break_before: true,
                    },
                ],
            }],
        });
        assert!(engine.observe(&telemetry, 60_000, false).is_empty());
    }

    #[test]
    fn zero_rpm_does_not_emit_fan_failure_and_event_buffer_is_bounded() {
        let mut engine = ThermalDiagnosticEngine::default();
        let mut telemetry = TelemetrySnapshot::empty_now(1);
        telemetry.fan_rows.push(crate::FanTelemetry {
            stable_id: "fixture:fan".into(),
            hwmon_device: "hwmon0".into(),
            hwmon_path: String::new(),
            input_path: String::new(),
            raw_label: None,
            display_label: "CPU Fan".into(),
            rpm: Some(0),
            source: String::new(),
            sampled_at_ms: 1,
            freshness: "fresh".into(),
            telemetry_available: true,
            telemetry_reason: "fresh_numeric".into(),
        });
        assert!(engine.observe(&telemetry, 1, false).is_empty());
        for timestamp in 1..=MAX_EVENTS + 10 {
            engine.observe(
                &TelemetrySnapshot::empty_now(timestamp as u64),
                timestamp as u64,
                true,
            );
        }
        assert_eq!(engine.events().len(), MAX_EVENTS);
    }
}
