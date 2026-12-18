use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use crate::{TelemetrySnapshot, ThermalNotificationPreferences};

const DEBOUNCE_MS: u64 = 1_000;
const MAX_SAMPLE_GAP_MS: u64 = 5_000;
const HYSTERESIS_C: f32 = 5.0;
const SEND_INTERVAL: Duration = Duration::from_secs(30);
const MAX_PENDING: usize = 16;
const MAX_SEEN_EVENTS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThermalNotification {
    pub id: &'static str,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, Default)]
struct TemperatureState {
    first_above_ms: Option<u64>,
    previous_observation_ms: Option<u64>,
    active: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ThermalNotificationEngine {
    temperature_states: BTreeMap<&'static str, TemperatureState>,
    seen_events: VecDeque<String>,
    pending: VecDeque<ThermalNotification>,
    last_sent: Option<Instant>,
    initialized: bool,
    suppress_until: Option<Instant>,
}

impl ThermalNotificationEngine {
    pub fn observe(
        &mut self,
        telemetry: &TelemetrySnapshot,
        preferences: &ThermalNotificationPreferences,
        now_unix_ms: u64,
        now: Instant,
    ) -> Option<ThermalNotification> {
        let snapshot_is_fresh = now_unix_ms
            .checked_sub(telemetry.timestamp_ms)
            .is_some_and(|age| age <= MAX_SAMPLE_GAP_MS);
        let mut new_events = Vec::new();
        for event in &telemetry.thermal_diagnostics {
            let key = format!(
                "{}:{}:{}:{}",
                event.timestamp_ms, event.source, event.evidence, event.explanation
            );
            if !self.seen_events.contains(&key) {
                if self.initialized {
                    new_events.push(event);
                }
                self.seen_events.push_back(key);
                if self.seen_events.len() > MAX_SEEN_EVENTS {
                    self.seen_events.pop_front();
                }
            }
        }
        if !self.initialized {
            self.initialized = true;
            self.suppress_until = Some(now + Duration::from_secs(60));
        } else {
            for event in new_events {
                if event.evidence.contains("resume gap") {
                    self.suppress_until = Some(now + Duration::from_secs(60));
                    continue;
                }
                if self.suppress_until.is_some_and(|until| now < until) {
                    continue;
                }
                if preferences.enabled
                    && preferences.temperature_trends
                    && event.evidence.starts_with("temperature increased")
                {
                    self.enqueue(ThermalNotification {
                        id: "thermal-temperature-trend",
                        title: "Thermal trend observed".into(),
                        body: "A rising temperature trend was reported. It is not an overheating or safety-limit diagnosis.".into(),
                    });
                } else if preferences.enabled
                    && preferences.sensor_availability
                    && (event.evidence.starts_with("availability=")
                        || event.evidence.contains("absent from the current inventory"))
                    && (event.severity == "notice" || preferences.recovery_notifications)
                {
                    self.enqueue(ThermalNotification {
                        id: "thermal-sensor-availability",
                        title: "Thermal sensor status changed".into(),
                        body: "Thermal telemetry availability changed. Open Cooling to review the sensor status and collection details.".into(),
                    });
                }
            }
        }

        let notifications_suppressed = self.suppress_until.is_some_and(|until| now < until);
        if preferences.enabled && snapshot_is_fresh && !notifications_suppressed {
            if let Some(notification) = self.observe_temperature(
                "cpu",
                "CPU",
                telemetry.cpu_temp_c,
                preferences.cpu_temperature_threshold_c,
                preferences,
                telemetry.timestamp_ms,
            ) {
                self.enqueue(notification);
            }
            if let Some(notification) = self.observe_temperature(
                "gpu",
                "GPU",
                telemetry.gpu_temp_c.filter(|_| {
                    telemetry
                        .gpu_temp_collected_at_ms
                        .and_then(|sampled| now_unix_ms.checked_sub(sampled))
                        .is_some_and(|age| age <= MAX_SAMPLE_GAP_MS)
                }),
                preferences.gpu_temperature_threshold_c,
                preferences,
                telemetry.timestamp_ms,
            ) {
                self.enqueue(notification);
            }
        } else {
            for state in self.temperature_states.values_mut() {
                state.first_above_ms = None;
                state.previous_observation_ms = None;
            }
        }

        if self.suppress_until.is_some_and(|until| now >= until) {
            self.suppress_until = None;
        }
        if self.suppress_until.is_some_and(|until| now < until) {
            return None;
        }
        if self
            .last_sent
            .is_some_and(|last_sent| now.duration_since(last_sent) < SEND_INTERVAL)
        {
            return None;
        }
        let notification = self.pending.pop_front()?;
        self.last_sent = Some(now);
        Some(notification)
    }

    fn observe_temperature(
        &mut self,
        key: &'static str,
        label: &str,
        value: Option<f32>,
        threshold: Option<u16>,
        preferences: &ThermalNotificationPreferences,
        timestamp_ms: u64,
    ) -> Option<ThermalNotification> {
        let state = self.temperature_states.entry(key).or_default();
        let Some(threshold) = threshold else {
            state.first_above_ms = None;
            state.previous_observation_ms = None;
            return None;
        };
        let Some(value) = value.filter(|value| value.is_finite()) else {
            state.first_above_ms = None;
            state.previous_observation_ms = None;
            return None;
        };
        if state
            .previous_observation_ms
            .is_some_and(|previous| timestamp_ms <= previous)
        {
            return None;
        }
        let previous = state.previous_observation_ms.replace(timestamp_ms);
        if state.active {
            if value <= f32::from(threshold.saturating_sub(HYSTERESIS_C as u16)) {
                state.active = false;
                state.first_above_ms = None;
                if preferences.recovery_notifications {
                    return Some(ThermalNotification {
                        id: if key == "cpu" {
                            "thermal-cpu-temperature"
                        } else {
                            "thermal-gpu-temperature"
                        },
                        title: format!("{label} temperature alert cleared"),
                        body: format!(
                            "Collected {label} temperature is {value:.0} °C, below the configured threshold with 5 °C hysteresis."
                        ),
                    });
                }
            }
            return None;
        }
        if value < f32::from(threshold) {
            state.first_above_ms = None;
            return None;
        }
        let Some(first_above) = state.first_above_ms else {
            state.first_above_ms = Some(timestamp_ms);
            return None;
        };
        if timestamp_ms.saturating_sub(first_above) < DEBOUNCE_MS
            || previous
                .is_none_or(|previous| timestamp_ms.saturating_sub(previous) > MAX_SAMPLE_GAP_MS)
        {
            state.first_above_ms = Some(timestamp_ms);
            return None;
        }
        state.active = true;
        state.first_above_ms = None;
        Some(ThermalNotification {
            id: if key == "cpu" {
                "thermal-cpu-temperature"
            } else {
                "thermal-gpu-temperature"
            },
            title: format!("{label} temperature threshold reached"),
            body: format!(
                "Collected {label} temperature is {value:.0} °C, at or above your configured {threshold} °C notification threshold. Hardware sample age is unknown."
            ),
        })
    }

    fn enqueue(&mut self, notification: ThermalNotification) {
        if let Some(existing) = self
            .pending
            .iter_mut()
            .find(|item| item.id == notification.id)
        {
            *existing = notification;
        } else {
            if self.pending.len() == MAX_PENDING {
                self.pending.pop_front();
            }
            self.pending.push_back(notification);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ThermalDiagnosticEvent, ThermalNotificationPreferences};

    fn prefs() -> ThermalNotificationPreferences {
        ThermalNotificationPreferences {
            enabled: true,
            cpu_temperature_threshold_c: Some(90),
            gpu_temperature_threshold_c: None,
            sensor_availability: true,
            temperature_trends: true,
            recovery_notifications: true,
        }
    }

    fn telemetry(timestamp_ms: u64, cpu_temp_c: Option<f32>) -> TelemetrySnapshot {
        let mut telemetry = TelemetrySnapshot::empty_now(timestamp_ms);
        telemetry.cpu_temp_c = cpu_temp_c;
        telemetry
    }

    #[test]
    fn temperature_notifications_are_opt_in_debounced_hysteretic_and_rate_limited() {
        let start = Instant::now();
        let mut engine = ThermalNotificationEngine::default();
        let disabled = ThermalNotificationPreferences::default();
        assert!(engine
            .observe(&telemetry(1_000, Some(95.0)), &disabled, 1_000, start)
            .is_none());

        let mut engine = ThermalNotificationEngine::default();
        assert!(engine
            .observe(&telemetry(1_000, Some(95.0)), &prefs(), 1_000, start)
            .is_none());
        assert!(engine
            .observe(
                &telemetry(61_000, Some(95.0)),
                &prefs(),
                61_000,
                start + Duration::from_secs(60),
            )
            .is_none());
        let alert = engine
            .observe(
                &telemetry(62_000, Some(96.0)),
                &prefs(),
                62_000,
                start + Duration::from_secs(61),
            )
            .unwrap();
        assert_eq!(alert.id, "thermal-cpu-temperature");
        assert!(engine
            .observe(
                &telemetry(63_000, Some(96.0)),
                &prefs(),
                63_000,
                start + Duration::from_secs(62),
            )
            .is_none());
        assert!(engine
            .observe(
                &telemetry(64_000, Some(84.0)),
                &prefs(),
                64_000,
                start + Duration::from_secs(91),
            )
            .is_some_and(|notification| notification.title.contains("cleared")));
    }

    #[test]
    fn stale_samples_and_startup_diagnostics_do_not_notify() {
        let start = Instant::now();
        let mut engine = ThermalNotificationEngine::default();
        let mut snapshot = telemetry(1_000, Some(99.0));
        snapshot.thermal_diagnostics.push(ThermalDiagnosticEvent {
            timestamp_ms: 1,
            source: "cpu.package".into(),
            severity: "notice".into(),
            evidence: "temperature increased by 6 °C".into(),
            explanation: "trend".into(),
            limitations: "advisory".into(),
        });
        assert!(engine.observe(&snapshot, &prefs(), 10_000, start).is_none());
        assert!(engine
            .observe(
                &telemetry(6_000, Some(99.0)),
                &prefs(),
                6_000,
                start + Duration::from_secs(1),
            )
            .is_none());
    }

    #[test]
    fn gpu_threshold_requires_its_own_recent_collection_timestamp() {
        let start = Instant::now();
        let mut engine = ThermalNotificationEngine::default();
        let mut preferences = prefs();
        preferences.gpu_temperature_threshold_c = Some(90);
        assert!(engine
            .observe(&telemetry(1_000, None), &preferences, 1_000, start,)
            .is_none());
        let mut snapshot = telemetry(61_000, None);
        snapshot.gpu_temp_c = Some(99.0);
        snapshot.gpu_temp_collected_at_ms = Some(1_000);
        assert!(engine
            .observe(
                &snapshot,
                &preferences,
                61_000,
                start + Duration::from_secs(60)
            )
            .is_none());
        snapshot.timestamp_ms = 62_000;
        snapshot.gpu_temp_collected_at_ms = Some(62_000);
        assert!(engine
            .observe(
                &snapshot,
                &preferences,
                62_000,
                start + Duration::from_secs(61)
            )
            .is_none());
        snapshot.timestamp_ms = 63_000;
        snapshot.gpu_temp_collected_at_ms = Some(63_000);
        assert!(engine
            .observe(
                &snapshot,
                &preferences,
                63_000,
                start + Duration::from_secs(62)
            )
            .is_some_and(|notification| notification.title.contains("GPU")));
    }
}
