# Hardware Support

Storage discovery and SMART support vary by controller, bridge, permissions,
and sandbox. Fixture coverage is not physical validation. Record model,
capacity, I/O, temperature source, and SMART comparisons against host sources
before claiming support; see [Storage Management](STORAGE_MANAGEMENT.md).

This document tracks real hardware validation evidence for the repository.

The v0.5.0 feature set adds read-only telemetry, storage views, and inert
settings export; it does not add new physical hardware validation evidence.
The exact Aura target and fan recovery paths remain unverified on real
hardware, and storage operations remain disabled.

Important rule:

- do not treat a feature, model, distro, or desktop environment as validated unless there is an actual record in the repository

The current code is capability-aware and degrades cleanly when services, permissions, or sysfs endpoints are missing, but that is not the same thing as broad hardware validation.

Phase 5 adds read-only inventory for kernel hwmon temperature inputs and ACPI thermal zones,
bounded in-memory temperature/RPM history, and advisory diagnostics. Fan RPM history uses only the
existing exact ASUS semantic CPU/GPU/Mid channels when `hardware_label` identity confidence is
present. Generic fan labels never establish a physical role. Up to three additional currently
available temperature sensor IDs can be selected for history. Generic temperature labels are not
mapped to CPU, GPU, VRM, memory, or other components without explicit evidence. Software fixtures
are not additional machine validation; no new sensor or cooling behavior has been physically
verified by this work.

## Current Evidence Status

Recorded machine validation entries:

- none committed yet

Implication:

- the repository currently has implementation coverage, not hardware-certification coverage
- unless a machine record is added, treat that machine or scenario as untested
- the production custom-fan-curve write allowlist is empty; no laptop is currently authorized for
  custom curve Apply

### Compatibility evidence matrix

These statuses describe only the evidence linked in this document. A read-only observation or
automated fixture does not verify a physical write, and no row below is a complete machine
validation record.

| Area / scope | Status | Evidence and date | Limit |
| --- | --- | --- | --- |
| Complete machine validation record | **Blocked** | None committed | No dated run with a named tester and the required startup, UI, service, and feature results exists. |
| G615JMR identity, fan discovery, and telemetry snapshot | **Read-only only** | [2026-10-06 discovery record](#structured-fan-discovery-record-read-only-no-physical-writes) | Readback and RPM snapshots only; no fan Apply, Auto restore, suspend/resume, or recovery test. |
| G615JMR provider and battery endpoint observations | **Read-only only** | [2026-10-08 follow-up](#g615jmr-follow-up-observation-2026-10-08-read-only) | `asusd` and `supergfxd` were absent in that session; no provider write was attempted. |
| G615JMR installed-target and Aura identity | **Read-only only** | [2026-08-21 installed-target audit](#structured-lighting-implementation-record-not-physical-validation) | Identity and packaging path evidence only; no physical RGB effect was observed. |
| G615JMR custom fan-curve Apply and Auto restoration | **Blocked** | [Fan write policy](#custom-fan-write-support-policy); physical workflow tracked by [#64](https://github.com/UdayaSri0/g-helper-linux/issues/64) | Production write allowlist is empty pending supervised evidence and maintainer review. |
| G615JMR native Aura RGB writes | **Safely disabled; physical validation NOT RUN** | [Lighting record](#structured-lighting-implementation-record-not-physical-validation); supervised validation remains tracked by [#63](https://github.com/UdayaSri0/g-helper-linux/issues/63) | Native discovery and diagnostics remain available, but unvalidated native RGB writes are rejected; disabling writes does not complete physical validation. |
| `asusd` / `supergfxd` missing flows, CPU write permissions, fan-count layouts, tray behavior | **Untested** | [Untested scenario list](#untested-and-not-yet-validated) | Existing implementation and fixture coverage are not machine-session evidence. |
| Additional ASUS models, Linux distributions, and desktop environments | **Not represented in current test fleet** | No complete machine records committed; the dated G615JMR entries above are limited observations | Do not infer compatibility outside the recorded G615JMR observations. |
| Manual fan percent, RPM target, and boost | **Unsupported** | [Fan write policy](#custom-fan-write-support-policy) | These controls are intentionally unavailable; no support claim is made. |
| RGB zones and per-key RGB | **Unsupported** | [Lighting implementation record](#structured-lighting-implementation-record-not-physical-validation) | These controls are intentionally unavailable; no support claim is made. |

`Verified` is reserved for a feature and environment covered by a completed, dated machine record.
The machine-specific evidence and scenario tables below remain the source for detailed results.

## Custom fan-write support policy

Fan telemetry, readable firmware curves, a structurally recognized ASUS curve ABI, writable kernel
files, helper availability, physical validation, and current write authorization are separate facts.
A compatible filename or an accepted sysfs write is not evidence that a curve is mechanically,
thermally, or recoverably safe on a laptop.

The runtime decision has four states:

- `read_only`: useful telemetry or curve readback is available, but there is no custom write route
- `unverified`: the expected ABI may be present and writable, but no approved physical-validation
  record exactly matches the current machine and software environment
- `unsupported`: the identity, channel mapping, ABI, or backend contradicts the reviewed contract
- `verified_write`: an approved record exactly matches and all live pre-write checks pass

Only `verified_write` authorizes custom curve Apply. Missing, unreadable, ambiguous, stale, or
contradictory evidence fails closed. Eligibility is re-evaluated for every Apply; a capability
observed at startup is not a retained authorization.

### Production support records

Production records are compiled into the reviewed binary and identify the exact system vendor, DMI
product/model, board vendor and board name, BIOS vendor and exact BIOS version, kernel release and
build identity, relevant driver identity/compatibility, ASUS WMI hwmon identity, approved CPU/GPU/Mid
channel labels, eight-point ABI, reset/readback behavior, safe envelope and minimum-duty evidence.
They also record recovery after interruption/restart, suspend/resume results, test date, tester,
maintainer review status, and committed physical-evidence references.

A proposed record is not eligible until supervised work under #64, a dated machine record under #65,
and maintainer review are complete. BIOS, kernel, driver, board, backend, or channel changes require a
new evidence review or an explicitly evidenced compatibility range; family prefixes and arbitrary
minimum versions are insufficient. Test-only verified fixtures must never be promoted into the
production record table. The G615JMR observations below remain read-only evidence and are not a
production write record.

Read-only RPM, temperatures, raw PWM values, current-curve readback, Import Current, draft editing,
and local preset import/export do not require a write record. Import Current never activates a
curve. The narrow Auto/BIOS recovery operation is evaluated separately: it may use only the already
recognized driver reset endpoint and cannot be repurposed as general write authorization.

### Structured lighting implementation record (not physical validation)

| Field | G615JMR target status |
| --- | --- |
| Model / DMI | ASUS ROG Strix G16; observed board `G615JMR_G615JMR`, matched by the narrow `G615JM` prefix |
| Keyboard brightness | Detected through `/sys/class/leds/asus::kbd_backlight`; read-only target evidence recorded, write not physically retested |
| Keyboard RGB | Native G615JMR discovery is implemented; native writes are **intentionally disabled pending supervised physical validation** |
| Keyboard zones | None exposed by the verified upstream capability record |
| Keyboard per-key RGB | Unsupported |
| ARGB / multi-zone | Unsupported |
| Lightbar / logo / rear lighting | Not claimed by this target mapping |
| Native identity | USB `0b05:19b6`, interface `00`, driver `asus` |
| Descriptor / report | SHA-256 `bdcf63294f0793588d96a966c08b1e28062b36b5fdf5d54e714b0102bf1e1094`; report ID `0x5d`; 63-byte payload / 64-byte write |
| Protocol | `asus-g615jm-laptop-aura-64` |
| Modes encoded | Static, Breathe, Rainbow Cycle, Rainbow Wave, Pulse |
| Backend priority | verified asusd RGB remains independently supported; native HID is diagnostics-only while validation is absent; sysfs brightness remains an independent fallback |
| Readback | No reliable hardware effect-state readback; accepted writes are not physical confirmation |
| Validation record | None committed; diagnostics reports `Physical target validation recorded: no` |
| Physical Apply observed | **No** |

The 2026-08-21 installed-target audit verified the physical identity and descriptor again, but the
installed package at that time contained an API-v1 helper and no Aura udev rule/alias. That explains
the observed read-only UI; it is installation-path evidence, not physical colour-change evidence.
Current source requires helper API v4 and validates the complete packaged payload before install.

This record describes the implementation allow-list and existing read-only discovery evidence. It
does not satisfy the validation requirements below and must not be advertised as working hardware.

### Structured fan discovery record (read-only; no physical writes)

| Field | G615JMR target observation on 2026-10-06 |
| --- | --- |
| Model / DMI / BIOS | ASUS ROG Strix G16 `G615JMR_G615JMR`; board `G615JMR`; BIOS `G615JMR.318` |
| Distro / kernel / desktop | Linux Mint 22.3; `7.0.0-38-generic`; Cinnamon on X11 |
| Fan backend | In-tree `asus_wmi` / `asus_custom_fan_curve`; privileged route unavailable in this session |
| Detected channels | CPU, GPU, Mid with kernel hardware labels, plus one separate unlabeled ACPI RPM row |
| RPM telemetry | Read on all four rows; current snapshot 2500 / 2800 / 3300 / 2520 RPM (CPU / GPU / Mid / unlabeled) |
| Curve read | Three ASUS channels, eight paired points each; `enable_mode=2`; raw PWM and converted percentages available |
| Curve write | Not available in this runtime: current session reports `fan_curve_writable=false`, `direct_write_ready=false`, `helper_write_ready=false` |
| Auto restoration | Implemented against the verified driver command; not physically tested |
| PolicyKit | Policy is installed/static source; no prompt/write attempted because installed helper API was incompatible |
| Suspend / resume / recovery | Not tested |
| Hysteresis | Unsupported; no verified ASUS Linux ABI |
| Validation boundary | Read-only discovery only; no curve Apply or Auto write has been physically validated |

This snapshot documents the exact environment that was inspected. It is not a completed machine
validation record and must not be generalized to other ASUS models or to successful fan writes.

### G615JMR follow-up observation (2026-10-08; read-only)

The normal-user probe exposed four RPM endpoints: one unlabeled `acpi_fan` endpoint and the verified
ASUS WMI CPU/GPU/Mid mappings. All four returned a fresh numeric zero in the captured idle snapshot;
`sensors` and direct sysfs agreed. This confirms source-to-display fidelity for that instant only. It
does not prove that four physical fans exist, that any fan was stopped, or that changing/nonzero RPM
has been validated. The canonical ACPI device identity was `PNP0C0B:00`; ASUS semantic IDs must remain
`asus-wmi:cpu`, `asus-wmi:gpu`, and `asus-wmi:mid` across volatile `hwmonN` renumbering.

The same read-only run found a compatible v0.4.0 privileged helper and PolicyKit with authorization
`not_checked`, a verified native Aura candidate (`0b05:19b6`, interface `00`) with a matching alias,
and a Battery `charge_control_end_threshold` selected through `power_supply_sysfs`. `asusd` and
`supergfxd` were absent optional providers. No hardware write or authentication prompt was attempted.

## G615JMR verification checklist

Read-only phase (required first):

- Record package/commit, kernel, BIOS, DMI model/board, and whether `asusd`/`supergfxd` are present.
- Capture `rog-helper privileged-status`, `sensors`, `fans`, `fan-caps`, `caps`,
  `lighting-diagnostics`, `hardware-report`, and `issue-report` as the normal user.
- Capture each hwmon `name`, `fan*_label`, `fan*_input`, and canonical `device` link at the same time.
- Re-sample at idle and during a normal user-approved workload without changing firmware fan mode;
  confirm a real 0-to-nonzero transition is reflected with fresh timestamps.
- Confirm CPU/GPU/Mid retain semantic IDs after reboot/hwmon renumbering and keep the ACPI row
  quarantined as unverified unless independent identity evidence is recorded.
- Confirm Setup refresh produces no PolicyKit dialog and missing optional providers are guidance only.
- Confirm native Aura identity, descriptor hash, interface `00`, unique alias target, helper API/category,
  and PolicyKit readiness; reject interface `01`, descriptor mismatch, ambiguity, or alias mismatch.
- Confirm the selected battery endpoint belongs to exactly one `type=Battery` device and read its
  current threshold; do not infer support from a filename on an unverified device.

Separately approved explicit Apply phase (one operation at a time):

- CPU: apply one reversible value, authenticate on the click, read it back, and restore the original.
- Fan curve: only the three verified ASUS semantic channels; save readback, apply a conservative
  validated eight-point curve, verify readback, then explicitly restore Auto/BIOS Default. Never write
  `fan*_input`, guess PWM semantics, or use the unknown ACPI endpoint.
- Battery: apply one allowed threshold through the selected provider, verify readback, then restore the
  original value.
- Native Aura: physical effects remain NOT RUN. The existing production write path is intentionally
  disabled; do not attempt a physical sequence until a separately reviewed and supervised validation
  tool is approved. Record results under #63 only after actual human observation.
- GPU mode: test only through `supergfxd`, respecting logout/reboot state; never substitute root access.

Stop on denial, cancellation, failed readback, identity change, alias mismatch, or thermal concern.
Attach the exact per-operation result before changing any support claim or validation flag.

The `lighting-test --safe-sequence` default invocation remains a read-only preflight. Native RGB
write requests are now rejected while physical validation is absent, including requests carrying the
legacy exact-target confirmation flag. Do not use a CLI flag as a safety override. PolicyKit success
or `accepted_no_readback` is not physical validation: a human must record each Static
colour, Breathe pair, Rainbow Cycle, four Rainbow Wave directions, Pulse, and final Static restore as
`observed`, `not observed`, or `uncertain`. Only a dated committed record may change this table.

## Untested and Not Yet Validated

The scenarios below are the minimum release hardware checks that still need real evidence unless a linked record is added.

| Scenario | Current status | Evidence location |
| --- | --- | --- |
| `asusd` missing flow | Untested | none |
| `supergfxd` missing flow | Untested | none |
| CPU readable but not writable | Untested | none |
| CPU writable | Untested | none |
| keyboard backlight readable but not writable | Untested | none |
| G615JMR native Aura RGB writes | Safely disabled pending supervised validation | physical validation NOT RUN; #63 remains open |
| native Aura PolicyKit and asusd-conflict flows | Untested | automated tests only |
| fan count `0` | Untested | none |
| fan count `1` | Untested | none |
| fan count `2` | Untested | none |
| fan count `3+` | Untested | none |
| fan manual percent works | Deliberately unsupported; no verified backend | not applicable |
| fan RPM target works | Deliberately unsupported; no verified backend | not applicable |
| fan curve works | Untested | none |
| fan sync mode works | Partially modeled; non-operational on current verified backend | none |
| fan boost mode works | Deliberately unsupported; depends on unsupported manual percent | not applicable |
| fan restore Auto works | Untested | none |
| hybrid CPU with physical cores != logical threads | Untested | none |
| tray visibility across desktop environments | Untested | none |

Update this table only when:

- a real test was run, and
- the supporting record was added to the repository

If a scenario is not represented in the available test fleet, mark it as:

- `Not represented in current test fleet`

and explain why in the notes column or linked record.

## What Counts As A Validation Record

A machine should only be treated as validated when all of the following are true:

- `rog-helperd` starts and exports the session DBus API
- the GTK UI starts and the main pages render without obvious layout breakage
- unsupported or blocked features explain why they are unavailable instead of acting fake-broken
- Diagnostics matches the actual machine state
- a completed validation record has been added to the repository

Use:

- [docs/HARDWARE_VALIDATION_TEMPLATE.md](HARDWARE_VALIDATION_TEMPLATE.md)

to create a real machine record after testing.

## Minimum Evidence To Capture Per Machine

Every real machine record should include:

- model
- distro
- kernel
- desktop environment
- CPU
- GPU
- `asusd` version or `missing`
- `supergfxd` version or `missing`
- tested date
- tester

Capture these commands:

```bash
cargo run -p rog-cli -- hardware-report > hardware-report.md
cargo run -p rog-cli -- issue-report > issue-report.md
cargo run -p rog-cli -- services
cargo run -p rog-cli -- dbus --filter "asus|rog|aura|kbd|keyboard|led|rgb|supergfx|power|upower"
cargo run -p rog-cli -- sensors
cargo run -p rog-cli -- fans
cargo run -p rog-cli -- fan-caps
cargo run -p rog-cli -- caps
cargo run -p rog-cli -- lighting-diagnostics
busctl --user introspect io.github.roghelper.Daemon /io/github/roghelper/Daemon
```

`hardware-report` is the preferred starting point. It uses read-only probes and produces a
Markdown record containing model, distro, kernel, desktop/session, CPU/GPU, installed service
versions and states, provider capabilities, fan/sensor endpoints, mapping confidence, and
permission/dependency results. Review the output, fill in the manual runtime fields, attach the
remaining command/screenshot evidence, and do not treat generated capability output as proof that
a hardware write succeeded.

For a public troubleshooting attachment, prefer `issue-report`: it consolidates backend and
policy/readiness evidence with default redaction and omits configuration/profile names, process
telemetry, hostname, and serial numbers. Neither report proves physical write behavior.

Capture these UI views when relevant:

- Dashboard warning area and quick controls
- CPU page
- GPU page
- Diagnostics page
- Lighting page when keyboard backlight or Aura/RGB support is exposed

When CPU or keyboard writes are blocked, also capture:

```bash
ls -l /sys/devices/system/cpu/cpufreq/policy*/scaling_governor
ls -l /sys/devices/system/cpu/cpufreq/policy*/energy_performance_preference
ls -l /sys/devices/system/cpu/cpufreq/policy*/scaling_{min,max}_freq
ls -l /sys/devices/system/cpu/intel_pstate/no_turbo
ls -l /sys/devices/system/cpu/cpu*/online
ls -l /sys/class/leds/*/brightness
find /sys/class/hwmon -maxdepth 3 -type f \( -name "fan*_input" -o -name "fan*_label" -o -name "pwm*" -o -name "fan*_target" \) -print
```

## Release Scenario Matrix

The rows below describe what the first release should eventually have evidence for. A single machine does not need to satisfy every row.

| Scenario | How to identify it | Expected behavior | Evidence to capture |
| --- | --- | --- | --- |
| `asusd` missing | use a machine or isolated test environment without it | profiles explain that `asusd` is required; battery control may use one verified standard power-supply threshold with a direct or typed privileged route | `services`, `dbus`, `caps`, Dashboard screenshot, Diagnostics screenshot |
| `supergfxd` missing | stop or remove `supergfxd`, or use a machine without it | GPU mode controls stay visible but clearly explain that `supergfxd` is required | `services`, `dbus`, `caps`, GPU screenshot, Diagnostics screenshot |
| CPU readable but not writable | CPU telemetry works, but CPU sysfs files are not writable by the current user | CPU telemetry remains visible, affected controls are read-only, and Diagnostics lists the blocked paths | `caps`, CPU Diagnostics copy, CPU screenshot, CPU sysfs `ls -l` output |
| CPU writable | CPU control sysfs paths are writable for the daemon user | at least one quick control and one policy control apply successfully | `caps`, CPU screenshot before/after, Diagnostics copy |
| keyboard backlight readable but not writable | keyboard brightness is readable but the LED `brightness` file is not writable | current brightness remains visible; an approved helper route offers authorization on Apply, otherwise the control explains its read-only state | Dashboard or Lighting screenshot, `caps`, LED `ls -l` output |
| Aura/RGB exposed by asusd | `caps` reports `has_aura: true` and the lighting backend is `asusd-aura` | RGB picker and backend-reported lighting modes are enabled when writable; brightness still works through Aura or sysfs fallback | `caps`, `lighting-diagnostics`, `dbus --filter "asus\|rog\|aura\|kbd\|keyboard\|led\|rgb"`, Lighting screenshot, Diagnostics copy |
| G615JMR native Aura | diagnostics identify `native-aura-hid` and the exact allow-listed target | device/protocol diagnostics remain visible; native RGB Apply is unavailable with a clear validation-pending reason; no PolicyKit request or HID write occurs | `caps`, `lighting-diagnostics`, Lighting screenshot; physical effects remain NOT RUN under #63 |
| asusd present without Aura/RGB | asusd service exists, but `caps` reports `has_aura: false` | RGB picker stays disabled with a clear “not exposed by asusd” or brightness-only fallback message | `caps`, `lighting-diagnostics`, DBus introspection output, Lighting screenshot |
| fan count `0` | no usable `fan_rows` are detected | UI does not invent fan rows; Diagnostics explains that fan telemetry is unavailable | `sensors`, Dashboard screenshot, Diagnostics screenshot |
| fan count `1` | exactly one `fan_rows` entry is detected | UI shows one row with a friendly label or `Fan 1` fallback | `sensors`, Dashboard screenshot, Diagnostics screenshot |
| fan count `2` | exactly two `fan_rows` entries are detected | UI shows exactly two rows in deterministic order | `sensors`, Dashboard screenshot, Diagnostics screenshot |
| fan count `3+` | three or more `fan_rows` entries are detected | UI expands to all detected rows without assuming a fixed layout | `sensors`, Dashboard screenshot, Diagnostics screenshot |
| fan curve backend available | exact recognized ASUS WMI mapping reports `has_fan_curves: true`; `fan_curve_writable` is a separate gate | Import Current shows eight raw/percentage pairs without prompting; Apply remains blocked unless the exact environment has an approved support record | `fan-caps`, `GetFanCurves`, Fans screenshot |
| fan restore Auto | narrowly mapped ASUS WMI reset endpoint | Restore Auto sends the driver factory/Auto command and firmware control physically resumes | `fans`, before/after readbacks and observation |
| hybrid CPU topology | physical cores != logical threads | CPU page shows correct physical-core count, logical-thread count, and all logical CPU rows | `caps`, CPU screenshot, CPU Diagnostics copy |

## Fan-Control Validation Fields

Include these fields in each machine record when fan testing is relevant:

- fan count detected
- semantic channel and exact kernel label
- RPM and curve hwmon identity plus canonical-device relationship
- RPM reading works
- manual percent status (currently deliberately unsupported)
- RPM target status (currently deliberately unsupported)
- fan curve works
- imported source, all eight raw PWM values, converted percentages, and enable mode
- direct/helper route and authorization success/cancel/deny state
- all eight post-write readbacks and enable-last result
- rollback result and recovery-marker arm/clear/restart behavior
- daemon/helper restart, suspend/resume, backend disappearance, and firmware-profile interaction
- sync status (unsupported on the current verified curve backend)
- boost status (currently deliberately unsupported)
- restore Auto works
- backend used
- notes/warnings

Keep `fan curve works` and `fan restore Auto works` as **Untested** until the supervised physical
workflow in `FAN_CONTROL_DISCOVERY.md` is recorded. Compilation and fixture tests are not hardware
validation.

## Lighting Validation Fields

Include these fields whenever lighting is tested:

- brightness working and backend used
- RGB physically changes: yes/no/not tested
- supported modes physically observed
- ARGB/multi-zone and per-key claims (normally `unsupported` unless independently verified)
- VID, PID, interface, driver, descriptor hash, report ID/size, and protocol family
- selected backend and alternatives suppressed
- PolicyKit success, denial/cancellation, helper unavailable, and active-asusd conflict results
- returned apply outcome, explicitly noting whether hardware readback exists

## How To Add Real Evidence

After testing on a real machine:

1. Copy [docs/HARDWARE_VALIDATION_TEMPLATE.md](HARDWARE_VALIDATION_TEMPLATE.md) into your notes or into a new committed record.
2. Fill in the template using only observed results.
3. Add links or pasted summaries for command outputs and screenshots.
4. Update the `Recorded machine validation entries` section in this file.
5. Update the `Untested / Not yet validated` table for any scenario the new record actually covers.

## Suggested Record Naming

If you want to add separate machine records, use a predictable name such as:

- `docs/hardware-validation/YYYY-MM-DD-model-name.md`

If you prefer to keep a smaller doc set, you can also paste the filled template directly into this file under a new `## Recorded Machines` section. Either approach is acceptable as long as the evidence is committed and reviewable.

## Current Unknowns

These areas still need more real machine coverage:

- exact ASUS model compatibility for `asusd` profile and charge-limit flows
- exact ASUS model compatibility for `asusd` Aura/RGB lighting flows
- exact ASUS model compatibility for `supergfxd` mode switching flows
- distro and desktop-environment differences for tray visibility
- how often keyboard backlight sysfs is readable but not writable across distros
- how often CPU write access can be granted safely without custom local policy work

Until real records exist here, treat support claims as “implemented in code” rather than “verified across hardware.”


## Guided first-run setup

Setup can detect ASUS WMI channels without enabling custom writes. The existing production evidence gate remains required. See [Smart Setup](SMART_SETUP.md).
