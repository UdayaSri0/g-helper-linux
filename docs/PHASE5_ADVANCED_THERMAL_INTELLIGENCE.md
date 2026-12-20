# Phase 5 Advanced Thermal Intelligence

## Status

The implemented Phase 5 software scope has passed local locked Rust validation,
package payload/security validation, isolated lifecycle modeling, and the
Ubuntu native GTK acceptance workflow. The prepared Debian development
candidate awaits supervised owner acceptance; it has not been installed.
Read-only sensor discovery, bounded daemon history, advisory diagnostics,
CPU/GPU and recognized fan RPM Cooling history, selectable additional
temperature history, a daemon-backed thermal report, and default-off desktop
notifications are implemented for currently exposed telemetry.

| Milestone | Status |
| --- | --- |
| 5A sensor discovery | Complete for reviewed hwmon/ACPI sources; broader vendor-specific readings deferred to Phase 6. |
| 5B history | Complete for CPU/GPU temperatures, verified ASUS fan roles, and up to three selected additional temperatures. |
| 5C diagnostics | Complete for exposed evidence; hardware throttle counters and vendor-specific limits remain unavailable/deferred. |
| 5D GUI | Complete for the available telemetry and history; unsupported readings remain unavailable rather than inferred. |
| 5E alerts and reports | Complete for optional notification-only alerts and the existing thermal report command. |
| 5F regression acceptance | Complete for software scope: local Rust/package checks, CI, isolated exact-package dpkg lifecycle, and package validation passed; physical validation remains deferred. |

Foundation hardening preserves last-success times through transient failures
and brief disappearance, disambiguates duplicate identities, and keeps history
in a single boottime domain. Broad per-core/GPU vendor thermal intelligence and
physical hardware validation remain deferred. Gate C remains deferred; issues
#64 and #65 remain open.

## Owner acceptance preflight

The 2026-12-19 pre-install read-only preflight matched the recorded target
identity and confirmed the installed Phase 4 package and its four executables
match the retained rollback artifact. The Phase 5 candidate has a successful
APT simulation with one package upgrade, no additional installs, removals, or
other upgrades; its runtime dependency metadata and maintainer scripts match
Phase 4. The existing provider reported temperatures and RPM telemetry, with
driver-reported Auto on the three recognized ASUS fan channels. Public
acceptance notes omit the specific readings and hardware identifiers.

The session daemon and privileged helper were inactive. No UI or daemon process
was running. A read-only probe found the system thermal manager active, while
the checked fan-specific controller services were inactive; inspected PWM
control files were root-owned and not writable by the desktop user. The user
configuration file was present with owner-only permissions; its contents were
not included in the report.

The root-owned recovery marker could not be checked because non-interactive
administrator authentication was unavailable. Since the privileged-status
probe can activate an inactive helper, it was not called. Guardian runtime
state and helper readiness are therefore unverified, and the installation
approval gate remains blocked pending a fresh authenticated `MARKER_ABSENT`
result. No installation, service activation, or hardware operation occurred.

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
memory. It records CPU/GPU temperatures, up to three verified ASUS CPU/GPU/Mid
fan RPM channels, and up to three user-selected additional temperatures. Fan
roles require a unique semantic `FanInfo` channel with `hardware_label`
confidence; generic endpoint labels and enumeration order never assign roles.
Zero RPM is an observation; unavailable RPM is a missing sample. CPU and GPU
series are admitted and transmitted first, followed by verified fan roles and
selected temperature IDs.
Missing points are explicit, session statistics survive ring eviction, and a
detected resume inserts a gap. Disappeared optional sensors receive one gap
marker and may be evicted after an hour of inactivity to make room. A timestamp
regression clears that sensor's retained ring and statistics. History uses
Linux boottime coordinates, which include suspend and are unaffected by
wall-clock/NTP changes; no samples are synthesized for missed cycles. Session
statistics are cumulative for the retained identity segment and differ from
statistics computed over a selected chart window. Daemon restart clears all
history.
The existing limits remain 16 retained series, 3,600 samples per series, eight
transmitted series, four windows, and 60 points per window. Each history row has
an explicit `temperature_celsius` or `fan_rpm` metric. Window statistics are
computed before downsampling; session statistics cover the bounded retained
identity segment. Selection preferences use the existing configuration and
are limited to three stable `hwmon:` or `thermal:` IDs. Deselecting a sensor
retires its history; a selected sensor that disappears keeps bounded history
and resumes only if the same ID returns. No history is written to disk.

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

The Cooling page has a time-range selector and separate CPU/GPU temperature,
verified fan RPM, and selected additional temperature graphs. CPU precedes GPU
when the window has room. Session and selected-window min/max/average/sample
statistics are labelled with their measurement unit. Advanced sensor rows show
provider, identity confidence, collection time, availability, unknown
component mappings, and source-age limitations. Stable-ID selection supports
three additional available temperature sensors and remains bounded to the
existing eight-series wire limit. Graphs preserve gaps and elapsed-time spacing
with the theme-aware `HistoryGraph` widget. The section adds no hardware
controls.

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
age remains unknown unless the provider supplies it. Queued notices are
discarded on preference changes, stale or missing telemetry, resume gaps, and
duplicate or regressed collection timestamps. GPU debounce counts distinct
GPU collection timestamps, not copies of a cached observation. Notices
continue while the UI is hidden and its process remains active; they stop when
the application exits. They are informational, not an emergency or
hardware-protection system. The CLI report includes typed session/window
history, verified role fan data, driver-reported cooling mode, and guardian
readiness where the existing session API exposes it; Auto is not firmware
confirmation. Notification delivery does not use the privileged helper or
modify hardware. The existing short UI histories for CPU utilisation and GPU
utilisation remain in place.

## Performance and test evidence

Release fixture measurements use five repetitions on the same host and
`--release --locked`. The `a8326a9` baseline and current working tree used
`cargo run -p rog-cli --example thermal_fixture_bench --release --locked`.
The table reports medians and observed ranges. Inventory scans use temporary
files and device symlinks, not physical sensors.

| Measurement | a8326a9 median (range) | Current median (range) |
| --- | ---: | ---: |
| 128-row inventory scan | 2.143 ms (2.140–2.197) | 2.151 ms (2.146–2.160) |
| 16-series history update | 767 ns (715–780) | 727 ns (712–762) |
| Four-range downsample per series | 92.703 µs (91.680–97.897) | 109.415 µs (108.270–134.773) |
| Fixture RSS increase filling 16 × 3,600 history points | 1,564 KiB (1,508–1,580) | 1,528 KiB (1,452–1,568) |

The downsampling increase reflects exact selected-window statistics calculated
before chart point reduction; at eight transmitted series it is about 0.88 ms
total. Other differences are within fixture variability and are not claimed as
gains. The daemon retains its existing one-second polling loop.

The maximum-shape D-Bus fixture (128 sensor rows, 8 × 4 × 60 history points,
64 diagnostics) is 375,248 bytes, below the 512 KiB budget. Release encoding
over 100 iterations measured a 4.788 ms median (4.773–4.819) versus 4.795 ms
(4.709–4.835) at baseline. Current maximum-shape UI map decoding over 100
iterations measured 13.304 ms median (13.131–13.700); there is no baseline
decode measurement. Cairo graph fixture drawing over 1,000 iterations was
111.319 µs median (109.786–132.285); this does not measure compositor or full
GTK update cost. RSS is the isolated fixture process delta, not long-running
daemon memory growth.

Discovery inspects at most 256 candidates per source and retains 128 rows;
history is bounded to 16 × 3,600 points, and
each D-Bus history response contains at most 8 × 4 × 60 points. Thermal UI and
CLI decoders limit row conversion to the corresponding wire caps. Downsampled
observations carry a `break_before` flag when omitted samples include a gap, so
the GUI preserves a line break even when a missing point cannot fit in the
budget. Fixture results do not measure compositor redraw cost, poll-loop
responsiveness under slow hardware, or GPU power-state impact. No thermal
stress test or physical control operation was performed.

Fixture tests cover hwmon and ACPI discovery, unit conversion, unknown component
mapping, malformed readings, missing inputs, and the discovery cap. History
tests cover limits, cumulative statistics, missing samples, timestamp regression,
window filtering, downsampling, and peak/gap preservation. Daemon tests cover
disappearance, resume gaps, bounded D-Bus output, and missing values. UI tests
cover optional decoding, range selection, visible gaps, elapsed-time
coordinates, and unknown mappings. A GTK fixture for empty, partial, missing,
and maximum graph input is wired into Ubuntu native acceptance; it was not run
locally because `xvfb-run` is unavailable.

Final command results and package checks are recorded in the acceptance
manifest. Local display-backed GTK tests require `xvfb-run`, which is not
installed here; the isolated Ubuntu native GTK CI job passed. The package
lifecycle model and an actual dpkg lifecycle in a user namespace with a
disposable root cover install, reinstall, exact Phase 4 to Phase 5 upgrade,
rollback, remove and purge. Maintainer service commands were stubbed inside
that root; no host package database was changed by those lifecycle tests.

## Live owner acceptance snapshot

On 2026-12-19 the owner-installed Phase 5 package was verified read-only. The
installed version and package checksums matched the reviewed candidate. The
previously running session daemon was still the deleted Phase 4 executable.
After confirming the recovery marker absent and fan control read-only, the
user service was reloaded and deliberately restarted once. The new session
daemon hash matched the installed package, and no unexpected service restart
was observed. The privileged helper answered API v4 requests and its watchdog
was configured, but the running helper executable hash remains unverified
pending the owner's authenticated read-only `/proc` check.

One existing daemon-backed collector recorded 21 successful snapshots over
ten minutes, with no missing reports or collection timestamp regression.
Hardware sample age was unknown. During that window the GUI process averaged
32.19% and peaked at 37.7% of one logical CPU, with RSS increasing from 217.7
to 225.4 MiB. The session daemon averaged 2.33% of one logical CPU and RSS
increased from 24.2 to 28.4 MiB. AT-SPI inspection and navigation occurred
during part of the interval, so this is a live observation rather than an
isolated rendering benchmark. Sustained GUI CPU use requires investigation
before acceptance. A follow-up 20-second sample while the About page was stationary
measured 18.4% of one logical CPU with stable 234.9 MiB RSS. A final redacted CLI thermal JSON report was 198,639 bytes
and returned in 19.14 ms. This measures CLI output size and round-trip time,
not D-Bus wire size or isolated encode/decode cost.

The owner-supplied screenshots show the Cooling safety state, history, fan
telemetry, sensor inventory, and notification settings. No physical fan
operation occurred. The screenshots are not checked into the repository.
Automatic GNOME portal capture returned cancellation. Only dark, wide-window
screenshots and the one-minute history range were available for visual review.

This acceptance found blockers that prevent integration into `Dev`:

- The CPU status helper returns `Throttling` at a fixed 95 °C threshold. It
  does not consume an explicit driver throttle flag or counter, although the
  project has no supported throttle event source. A temperature threshold
  must not be presented as confirmed throttling.
- The Cooling page visibly exposes `Return to Auto / BIOS` while the reported
  control mode is read-only and the Guardian is unarmed. No action was
  activated. Gate this operation on a valid supported recovery state and
  disable it otherwise.
- The CLI writes the general fan-control mode (`read_only`) to
  `driver_reported_mode`, while the GUI derives driver-reported Auto from a
  curve enable-mode readback. Separate control eligibility from driver
  readback and continue to mark firmware state unconfirmed.
- The measured GUI CPU use is high and needs an isolated redraw/animation
  investigation.

Corrective development is in progress on the existing feature branch. The
current source changes remove temperature-only throttle labels, limit visible
Auto actions to Guardian-armed recovery, separate CLI control access from
per-channel driver readback, clarify CPU authorization and blocked RGB writes,
and skip idle UI refresh work. The history graph now uses theme foreground
colors and presents session and selected-window statistics on separate lines.
The corrective source has passed workspace and CI validation, but it is not a
new accepted candidate. Whole-process GUI performance acceptance and a
corrected package remain outstanding. Physical fan mapping and firmware behavior remain
unverified. Gate C remains deferred. The detailed, redacted runtime evidence
is kept outside the repository at the owner's Phase 5 acceptance directory.

The UI and session daemon now expose a source build identity in the additive
`GetDaemonInfo` response. The UI treats missing or mismatched identity as a
stale session service and asks the owner to check recovery state before using
the existing service restart action. The privileged helper's running-process
build identity and Debian package version are not yet reported independently.

An owner can compare an already-running privileged helper without activating
it. This requires ordinary interactive administrator authentication and only
reads process metadata and executable bytes. It does not start or restart the
service:

```sh
sudo sh -c 'set -eu; unit=rog-helper-privileged.service; pid=$(systemctl show -p MainPID --value "$unit"); if [ -z "$pid" ] || [ "$pid" = 0 ]; then echo "helper inactive; no running hash to compare"; exit 0; fi; exe=$(readlink "/proc/$pid/exe"); printf "pid=%s\nrunning_exe=%s\n" "$pid" "$exe"; sha256sum "/proc/$pid/exe" /usr/libexec/rog-helper-privileged'
```

Matching hashes show that the running process bytes match the installed path
at comparison time. An inactive helper is deliberately left inactive. A
separate helper build identity may be considered with a reviewed additive API
change.

## Known limitations and next steps

Availability currently describes the read result, not persistent unsupported
hardware states or device suspended state. Component identity is unknown for
generic hwmon/ACPI readings unless established by an explicit source mapping.
GPU hotspot, VRAM, vendor throttling, and ASUS platform sensor coverage are not
added by these milestones. Role-specific RPM history uses only the exact
verified ASUS semantic channels; other endpoints stay unidentified. Collection
timestamps do not establish hardware sample age. Remaining corrective work
includes repeatable foreground/background process profiling, full theme and
narrow-window acceptance, privileged-helper process hash verification, and
owner review of a corrected candidate. No physical thermal validation is
implied.

## Corrective fixture measurements

On the owner's x86_64 Intel Core i7-14650HX system with kernel 7.3.0-15-generic,
optimized test-profile fixture runs used five repeated batches. At checkpoint
`480f3f8`, median Cairo history-graph draw time was 64.096 µs per draw, compared
with 62.620 µs for the corrective source. Maximum-shape thermal D-Bus map decode
was 6.893 ms per 100-row batch at the checkpoint and 6.353 ms for the corrective
source. The decoder is unchanged, so these numbers show run-to-run fixture
variation rather than an optimization claim. These fixtures do not measure
whole-process CPU/RSS, GTK event-loop cost, hidden-window rendering, real D-Bus
transport, GUI refresh work, live GPU power, or physical sensor effects.

A subsequent release-profile Cairo fixture run measured five batches of 1,000
draws each. Per-draw batch times were 93.161, 71.900, 70.381, 69.914, and
69.900 microseconds, with a median of 70.381 microseconds. The first batch was
an apparent warm-up outlier. This is a graph-draw fixture measurement and does
not establish whole-process GUI or daemon CPU/RSS performance.

## Corrected development package

A Debian development candidate was built from source commit
`cff7ae1819716d5031863b4c429838493c393e20` as
`~/Documents/G-Helper-Validation/Phase-5/rog-helper_0.5.0+phase5.20261220.1_amd64.deb`.
Its SHA-256 is
`2a1c3f333455b824bf17e0eb447b5915ad1c306fab735bc76ce8691dfda6ced7`. The
public application version remains `0.5.0`. Payload validation passed and
dependencies and maintainer scripts match the previous Phase 5 and accepted
Phase 4 packages. Isolated package ownership lifecycle tests passed. Actual
`dpkg` transactions for this candidate were not run locally because the
transaction harness requires root. The package was not installed.

The artifact directory contains the source manifest, package comparison,
checksums, fixture measurement, acceptance record, and supervised upgrade and
rollback notes. Whole-process GUI measurements and privileged-helper process
provenance remain pending. The package is a development review candidate and
does not imply owner acceptance or physical validation.
