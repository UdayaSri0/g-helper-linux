use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::TelemetrySnapshot;

const MAX_EVENTS: usize = 128;
const TREND_DELTA_C: f32 = 5.0;
const TREND_INTERVAL_MS: u64 = 60_000;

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
    sensor_states: BTreeMap<String, String>,
    fan_states: BTreeMap<String, String>,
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
        self.sensor_states.retain(|id, _| {
            telemetry
                .thermal_sensors
                .iter()
                .any(|sensor| &sensor.id == id)
        });
        for sensor in telemetry.thermal_sensors.iter().take(128) {
            let previous = self
                .sensor_states
                .insert(sensor.id.clone(), sensor.availability.clone());
            if sensor.availability != "available"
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
        self.fan_states.retain(|id, _| {
            telemetry
                .fan_rows
                .iter()
                .any(|fan| &fan.display_label == id)
        });
        for fan in telemetry.fan_rows.iter().take(128) {
            let state = if fan.telemetry_available && fan.rpm.is_some() {
                "available"
            } else {
                "unavailable"
            };
            let previous = self
                .fan_states
                .insert(fan.display_label.clone(), state.into());
            if state == "unavailable" && previous.as_deref() != Some(state) {
                self.push(event(
                    timestamp_ms,
                    fan.display_label.clone(),
                    "notice",
                    format!("telemetry_reason={}", fan.telemetry_reason),
                    "Fan RPM telemetry is unavailable.",
                    "Zero RPM alone is not classified as fan failure; physical fan motion is not verified.",
                ));
            } else if state == "available"
                && previous
                    .as_deref()
                    .is_some_and(|previous| previous == "unavailable")
            {
                self.push(event(
                    timestamp_ms,
                    fan.display_label.clone(),
                    "information",
                    "RPM telemetry is reporting again",
                    "Fan RPM telemetry is available again.",
                    "Reported RPM does not verify physical fan motion.",
                ));
            }
        }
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
                let Some(value) = point.value else {
                    break;
                };
                recent_segment.push(value);
                if point.break_before {
                    break;
                }
            }
            let (Some(&last), Some(&first)) = (recent_segment.first(), recent_segment.last())
            else {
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
            points: vec![],
            stats: HistoryStats::default(),
            windows: vec![ThermalHistoryWindow {
                range_seconds: 60,
                points: vec![
                    HistoryPoint {
                        timestamp_ms: 1,
                        value: Some(50.0),
                        break_before: false,
                    },
                    HistoryPoint {
                        timestamp_ms: 2,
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
    fn does_not_infer_a_trend_across_a_missing_history_interval() {
        let mut engine = ThermalDiagnosticEngine::default();
        let mut telemetry = TelemetrySnapshot::empty_now(1);
        telemetry.thermal_history.push(ThermalHistorySnapshot {
            sensor_id: "cpu.package".into(),
            points: vec![],
            stats: HistoryStats::default(),
            windows: vec![ThermalHistoryWindow {
                range_seconds: 60,
                points: vec![
                    HistoryPoint {
                        timestamp_ms: 1,
                        value: Some(50.0),
                        break_before: false,
                    },
                    HistoryPoint {
                        timestamp_ms: 2,
                        value: Some(60.0),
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
