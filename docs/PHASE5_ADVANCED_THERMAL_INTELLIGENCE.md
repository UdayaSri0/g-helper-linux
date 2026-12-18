# Phase 5 Advanced Thermal Intelligence

## Status

Phase 5 remains partial. Read-only sensor discovery, bounded daemon history,
advisory diagnostics, a CPU/GPU Cooling history view, a daemon-backed thermal
report, and default-off desktop thermal notifications are implemented.
Foundation hardening preserves last-success times through transient failures
and brief disappearance, disambiguates duplicate identities, and keeps history
in a single boottime domain. Full per-core/GPU thermal intelligence,
user-selected additional history, fan RPM history, comprehensive native GUI
acceptance, final package acceptance, and wider hardware validation remain
partial or deferred. Gate C remains deferred; issues #64 and #65 remain open.

## Architecture and safety

The session daemon collects the inventory through `ThermalSensorProvider` in
the provider crate and carries it in `TelemetrySnapshot`. The existing
unprivileged UI-to-session-daemon D-Bus path transports the optional
`thermal_sensors` field. The privileged helper is not involved. Discovery opens
only `temp*_input` and ACPI zone `temp` files for reading; it never opens fan
control endpoints. The production custom fan-write allowlist is unchanged.

The provider inspects at most 256 candidates from each of hwmon and ACPI and
retains at most 128 readings. The bounded output alternates source classes so a
large hwmon inventory cannot starve ACPI rows.
hwmon and ACPI IDs hash the canonical sysfs `device` relationship and channel,
so class-directory renumbering does not change IDs when that relationship is
available. The digest keeps absolute sysfs paths out of the identifier. Such
IDs have medium identity confidence; fallback IDs based on the class device
directory are marked low confidence and can change after renumbering. Distinct
device paths remain distinct even when labels or basenames match. Duplicate
interfaces use a fixed-size digest of base identity and canonical interface
path. Identifiers are bounded to 128 bytes for history compatibility; other
wire strings are capped at 256 characters. Existing CPU,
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
rows. Last successful collection time is retained in a bounded one-hour cache
across brief disappearance and consecutive failures; a failed reading never
reuses an old numeric value or appears current.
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
gaps, plot elapsed-time coordinates, and use the existing theme-aware
`HistoryGraph` widget. Sensor rows show provider, identity confidence,
collection time, available values or unavailable states, unknown component
mappings, and the source-age limitation. The section adds no hardware controls.

The daemon now records bounded advisory events for sensor availability
transitions, unavailable fan telemetry, observed resume gaps, and sustained
temperature rises. The trend criterion is explicitly observational; events do
not establish a thermal safety limit or overheating. No supported CPU/GPU
thermal throttle event source is currently available. The `rog-helper
thermal-report` command reads the daemon's current snapshot without starting a
new poller and supports `--json`; it omits raw sensor IDs, paths, GPU UUIDs, and
bus IDs by default, and includes primary CPU/GPU temperature availability,
sensor collection metadata, fan telemetry, bounded history windows, and recent
events. Desktop notifications use the GTK application notification API and are
disabled by default. Thresholds are user preferences, not safety limits;
temperature notices require fresh collection timestamps and apply debounce,
hysteresis, rate limiting, and a startup/resume quiet period. Hardware sample
age remains unknown unless the provider supplies it. Notification delivery
does not use the privileged helper or modify hardware. The existing short UI
histories for CPU utilisation and GPU utilisation remain in place.

## Performance and test evidence

The reproducible release fixture benchmark is
`cargo run -p rog-cli --example thermal_fixture_bench --release --locked`. At
the `6152d0b` baseline, one run measured a 128-reading scan at 2.14 ms mean, a
full 16-series history update at 0.75 µs per daemon tick, and four-range
snapshot/downsampling at 92.2 µs per series (about 0.74 ms for eight series).
The fixture process RSS increased by 1,660 KiB while filling all 16 × 3,600
history slots. After foundation changes, the same harness measured 2.218 ms,
725 ns, 89.286 µs per series (0.714 ms for eight series), and 1,628 KiB,
respectively. These are single-run measurements; the small differences are
within expected runner noise and are not presented as a performance gain.
Fixture scans use temporary files and canonical device symlinks; no physical
sensor was opened. The existing one-second collection loop remains in place.

A separate maximum-shape response fixture encoded 128 sensor rows, 8 × 4 × 60
chart points, 64 diagnostic events, and the optional GPU temperature timestamp
into 369,744 D-Bus bytes, below the 512 KiB response budget. The previous
release-profile measurement was 4.71 ms mean over 100 encodes; the current
post-change debug test measured 25.7 ms and is not directly comparable. A new
post-change release encode benchmark remains outstanding.

Discovery inspects at most 256 candidates per source and retains 128 rows;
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
cover optional decoding, range selection, visible gaps, elapsed-time
coordinates, and unknown mappings. A GTK fixture for empty, partial, missing,
and maximum graph input is wired into Ubuntu native acceptance; it was not run
locally because `xvfb-run` is unavailable.

At the previous checkpoint, the initial sensor-inventory milestone passed locked workspace build and tests,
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
added by these milestones. Role-specific fan RPM history and user-selected
additional temperature history remain deferred because generic endpoints do
not establish physical fan role and no persistent selection contract exists.
Collection timestamps do not establish hardware sample age. Remaining work
includes broadening fixtures, running GTK acceptance in CI, measuring
post-change performance, completing package lifecycle validation, and final
independent review.
