# Phase 5 Advanced Thermal Intelligence

## Status

Phase 5 is in progress. The first Phase 5A software milestone adds a read-only
inventory of kernel hwmon temperature inputs and ACPI thermal zones. Thermal
history, diagnostics, alerts, reports, and the Thermal Intelligence interface
remain unimplemented. Gate C remains deferred; issues #64 and #65 remain open.

## Architecture and safety

The session daemon collects the inventory through `ThermalSensorProvider` in
the provider crate and carries it in `TelemetrySnapshot`. The existing
unprivileged UI-to-session-daemon D-Bus path transports the optional
`thermal_sensors` field. The privileged helper is not involved. Discovery opens
only `temp*_input` and ACPI zone `temp` files for reading; it never opens fan
control endpoints. The production custom fan-write allowlist is unchanged.

The provider caps discovery at 128 readings and each wire string at 256
characters. The encoder also caps its response at 128 rows. Existing CPU,
GPU, storage, and fan telemetry sources continue to be collected by their
current providers; this inventory does not infer that a generic temperature
belongs to the CPU, GPU, motherboard, memory, or another component.

## Sensor data contract

Each reading includes a provider-qualified identifier, original hardware label,
display name, component mapping, optional numeric value, unit, provider,
collection timestamp, last successful collection timestamp, optional source
sample age, availability, identity confidence, and diagnostic reason. Component
and identity confidence remain `unknown` unless a source mapping is established.
Sysfs does not supply the physical sensor sample age, so it is left unset; the
GUI identifies the age as unknown and a successful read is not described as a
fresh hardware sample.

Malformed values and temporary read failures remain visible as unavailable
rows. Temperature values are interpreted as millidegrees Celsius and accepted
only when finite and within the provider's broad parser sanity range of -100 to
250 °C. This range rejects malformed data; it is not a safety limit or
manufacturer thermal threshold.

## Providers and availability

The new inventory reads generic hwmon `temp*_input` files and ACPI thermal-zone
`temp` files. Existing provider coverage includes CPU telemetry (utilisation,
per-core utilisation/frequency, average frequency, package energy-derived
power where available), NVIDIA telemetry through the bounded existing
`nvidia-smi` provider, GPU/hwmon temperature readings, power-supply telemetry,
storage temperatures, and labeled fan RPM endpoints.

This milestone does not add AMD/Intel GPU clocks or throttling counters,
VRAM/hotspot classification, ASUS platform or VRM mapping, battery temperature,
or new external GPU commands. Missing, ambiguous, or privilege-requiring
sources remain unavailable. No sensor on the owner's laptop has been
physically validated for this milestone.

## History, diagnostics, GUI, alerts, and CLI

The application currently keeps short CPU/GPU display histories in the UI, but
Phase 5's daemon-owned multi-range thermal history engine has not been added.
There is no new evidence-based thermal diagnostic engine, notification alert
configuration, or thermal report command yet. The existing Cooling page now
contains a collapsed “Advanced thermal sensors” section that displays source
labels, available values or unavailable states, unknown component mappings,
and the source-age limitation. It adds no hardware controls.

## Performance and test evidence

No separate performance benchmark has been run. Discovery is bounded to 128
rows and runs within the existing daemon collection loop; exact CPU, memory,
polling, and D-Bus cost measurements remain outstanding. No thermal stress test
or live hardware access was performed.

Fixture tests cover hwmon and ACPI discovery, unit conversion, unknown component
mapping, malformed readings, missing inputs, and the discovery cap. A daemon
test covers additive D-Bus serialization and omission of unknown source sample
age. Locked workspace build, tests, formatting, and Clippy checks passed for
this milestone. The Cargo audit policy suite passed (17 tests), and `cargo
audit` completed against the fetched advisory database with four configured
allowed warnings and no deny-level advisory result. Focused package integration
and release workflow tests passed. GTK native acceptance could not run because
`xvfb-run` is unavailable; package build, payload validation, and
upgrade/rollback review remain outstanding.

## Known limitations and next steps

Availability currently describes the read result, not persistent unsupported
hardware states or device suspend state. D-Bus clients can decode the optional
field, but the GUI does not render it. The next steps are to improve explicit
availability states and component mappings from documented source interfaces,
then implement bounded daemon-owned history, diagnostics, responsive UI,
optional alerts/reports, and their fixture, GUI, performance, packaging, and
safety regression coverage.
