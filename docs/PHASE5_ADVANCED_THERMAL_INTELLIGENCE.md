# Phase 5 Advanced Thermal Intelligence

## Status

Phase 5 is in progress. Phase 5A has a read-only inventory of kernel hwmon
temperature inputs and ACPI thermal zones. Phase 5B has an in-memory daemon
history engine and bounded range snapshots. Phase 5D has a first Cooling page
history view and advanced sensor list. Evidence-based diagnostics, alerts,
reports, a fuller component dashboard, and hardware compatibility expansion
remain unimplemented. Gate C remains deferred; issues #64 and #65 remain open.

## Architecture and safety

The session daemon collects the inventory through `ThermalSensorProvider` in
the provider crate and carries it in `TelemetrySnapshot`. The existing
unprivileged UI-to-session-daemon D-Bus path transports the optional
`thermal_sensors` field. The privileged helper is not involved. Discovery opens
only `temp*_input` and ACPI zone `temp` files for reading; it never opens fan
control endpoints. The production custom fan-write allowlist is unchanged.

The provider inspects at most 512 temperature candidates and retains at most
128 readings in deterministic identifier order.
hwmon and ACPI IDs hash the canonical sysfs `device` relationship and channel,
so class-directory renumbering does not change IDs when that relationship is
available. The digest keeps absolute sysfs paths out of the identifier. Such
IDs have medium identity confidence; fallback IDs based on the class device
directory are marked low confidence and can change after renumbering. Distinct
device paths remain distinct even when labels or basenames match. Each wire
string is capped at 256 characters. Existing CPU,
GPU, storage, and fan telemetry sources continue to be collected by their
current providers; this inventory does not infer that a generic temperature
belongs to the CPU, GPU, motherboard, memory, or another component.

The session daemon owns one 1-second history update alongside the existing
collection loop. It retains at most 16 sensor IDs and 3,600 points per ID in
memory. CPU and GPU series are admitted and transmitted before optional series.
Missing points are explicit, session statistics survive ring eviction, and a
detected resume inserts a gap. Disappeared optional sensors receive one gap
marker and may be evicted after an hour of inactivity to make room. A timestamp
regression clears that sensor's retained ring and statistics. History uses
Linux boottime coordinates, which include suspend and are unaffected by
wall-clock/NTP changes; no samples are synthesized for missed cycles. Session
statistics are cumulative for the retained identity segment and differ from
statistics computed over a selected chart window. Daemon restart clears all
history.
Telemetry exposes at most eight series, with 60 points for each of the 1-, 5-,
15-, and 60-minute windows. Sensor IDs are limited to 128 bytes in the history
engine. No history is written to disk.

## Sensor data contract

Each reading includes a provider-qualified identifier, original hardware label,
display name, component mapping, optional numeric value, unit, provider,
collection timestamp, last successful collection timestamp, optional source
sample age, availability, identity confidence, and diagnostic reason. Component
mappings remain `unknown` unless a source mapping is established. Identity
confidence is `medium` when a canonical sysfs device link is available and
`low` for the numbered class-directory fallback.
Sysfs does not supply the physical sensor sample age, so it is left unset; the
GUI identifies the age as unknown and a successful read is not described as a
fresh hardware sample.

Malformed values and temporary read failures remain visible as unavailable
rows. Last successful collection time is cached for currently discovered
readings; a failed reading is omitted, so an old value is never shown as current.
Device suspension is not inferred from a failed read. Temperature values are interpreted as millidegrees Celsius and accepted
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

The Cooling page now has a time-range selector and CPU/GPU temperature graphs,
session min/max/average/sample statistics, and a collapsed “Advanced thermal
sensors” section. The graphs use the daemon's bounded history, preserve visible
gaps, and use the existing theme-aware `HistoryGraph` widget. Sensor rows show
source labels, available values or unavailable states, unknown component
mappings, and the source-age limitation. The section adds no hardware controls.

The daemon now records bounded advisory events for sensor availability
transitions, unavailable fan telemetry, observed resume gaps, and sustained
temperature rises. The trend criterion is explicitly observational; events do
not establish a thermal safety limit or overheating. No supported CPU/GPU
thermal throttle event source is currently available. The `rog-helper
thermal-report` command reads the daemon's current snapshot without starting a
new poller and supports `--json`; it omits raw sensor IDs, paths, GPU UUIDs, and
bus IDs by default. Notification preferences and delivery remain unimplemented.
Recovery status appears in advisory events, but no notifications are sent. The
existing short UI histories for CPU utilisation and GPU utilisation remain in
place.

## Performance and test evidence

The reproducible release fixture benchmark is
`cargo run -p rog-cli --example thermal_fixture_bench --release --locked`. On
the 2026-12-16 local development runner, one run measured a 128-reading scan at
2.14 ms mean, a full 16-series history update at 0.75 µs per daemon tick, and
four-range snapshot/downsampling at 92.2 µs per series (about 0.74 ms for eight
series). The fixture process RSS increased by 1,660 KiB while filling all
16 × 3,600 history slots. Fixture scans use temporary files and canonical
device symlinks; no physical sensor was opened. These measurements satisfy a
5 ms local budget for one full inventory scan plus eight history snapshots.
They are a single-run development measurement, not a distribution or a
before/after comparison. The existing one-second collection loop remains in
place; topology is still rescanned each tick because the measured fixture cost
is below that budget.

A separate maximum-shape response fixture encoded 128 sensor rows, 8 × 4 × 60
chart points, and 64 diagnostic events into 369,672 D-Bus bytes. In a release
test profile, 100 encode-and-serialize runs averaged 4.71 ms; the fixture
enforces a 512 KiB response budget.

Discovery inspects at most 512 temperature candidates and retains 128 rows;
history is bounded to 16 × 3,600 points, and
each D-Bus history response contains at most 8 × 4 × 60 points. Thermal UI and
CLI decoders limit row conversion to the corresponding wire caps. Downsampled
observations carry a `break_before` flag when omitted samples include a gap, so
the GUI preserves a line break even when a missing point cannot fit in the
budget. D-Bus decoding, full daemon CPU, UI redraw cost, GPU power-state impact,
and missing/slow-device scheduling remain unmeasured. No thermal stress test or
live hardware access was performed.

Fixture tests cover hwmon and ACPI discovery, unit conversion, unknown component
mapping, malformed readings, missing inputs, and the discovery cap. History
tests cover limits, cumulative statistics, missing samples, timestamp regression,
window filtering, downsampling, and peak/gap preservation. Daemon tests cover
disappearance, resume gaps, bounded D-Bus output, and missing values. UI tests
cover optional decoding, range selection, visible gaps, and unknown mappings.

The initial sensor-inventory milestone passed locked workspace build and tests,
formatting, Clippy, the Cargo audit policy suite (17 tests), `cargo audit` (four
configured allowed warnings), and focused package integration/release workflow
tests. Native GTK acceptance could not run locally because `xvfb-run` is
unavailable. Detailed before/after performance comparisons, native GTK
acceptance, final package build, and upgrade/rollback review remain outstanding.

## Known limitations and next steps

Availability currently describes the read result, not persistent unsupported
hardware states or device suspended state. Component identity is unknown for
generic hwmon/ACPI readings unless established by an explicit source mapping.
GPU hotspot, VRAM, vendor throttling, and ASUS platform sensor coverage are not
added by these milestones. Thermal thresholds and alerts remain absent. Next
steps are documented source mappings, broader diagnostics, optional
notifications and reports, and the corresponding cross-vendor fixture, GUI,
performance, package, and safety regression coverage.
