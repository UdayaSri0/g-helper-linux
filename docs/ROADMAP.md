# Roadmap

Storage Management 1.0 adds read-only inventory, I/O, volume, temperature,
and supported SMART views. Hardware-specific label/health coverage and more
logical-volume attribution remain future work; see
[Storage Management](STORAGE_MANAGEMENT.md).

Storage UI 2.0 adds the persistent responsive master-detail view, in-place
telemetry and graph updates, and separate Overview, Performance, Health & SMART,
and volume tabs. Real-device hotplug, scroll-stability, and prompt-free GUI
acceptance still require manual verification before production promotion.

Storage UI 2.1 improves compact drive selection, structured health/volume
presentation, tab-specific stack height, and paired I/O histories. Filesystem
capacity is now reported separately from partition size. Screenshot and real
device acceptance remain required before production promotion.

Storage Management Stage 3 adds read-only operation previews with fresh target
checks, explicit blockers, and an authorization classification. It does not
execute storage operations or request PolicyKit authorization. Real-device
comparisons and any future execution design require separate review.

Stage 4A's disabled execution foundation is merged into `Dev`; issue #155
continues in an isolated acceptance branch for verified mount and unmount via
caller-bound PolicyKit and UDisks2, with confirmation and authoritative
readback. Execution remains disabled because UDisks2 cannot atomically bind
the expected target identity at the method call. Full mocked integration,
Flatpak, and physical hardware acceptance remain pending; the acceptance
branch is not a production release. Stage 4B is separate higher-risk work:
partition creation/deletion, formatting, resizing, and filesystem verification
or repair each require their own risk assessment, authorization, recovery, and
acceptance tests.

This roadmap reflects the current repository state as implemented today. It is intentionally organized around what already exists, what is actively evolving, and what is still missing.

## Advanced Thermal Intelligence (Phase 5)

The read-only software foundation includes kernel sensor discovery, bounded
boottime history, exact verified ASUS fan RPM history, three persisted
additional-temperature selections, advisory diagnostics, notification-only
alerts, Cooling graphs, and a redacted thermal report. Final software
acceptance, package lifecycle and mixed-version review, native GUI CI, and owner
acceptance remain pending. Per-core thermal sensors, vendor GPU throttle
counters, hotspot/VRAM attribution, motherboard/VRM mapping, and physical
thermal validation remain unsupported or deferred to later work. Gate C remains
deferred; issues #64 and #65 remain open.

Older milestone-era roadmap text described several features as future work even after they had been implemented. This file is meant to correct that drift.

## Already Implemented

The following features are present in the current codebase.

### Core architecture

- Rust workspace with dedicated crates for:
  - shared domain model
  - providers
  - daemon
  - UI
  - CLI
- Session-DBus daemon for UI communication
- Capability-driven UI behavior
- Diagnostics CLI for service and DBus inspection

### Providers and integrations

- `UPower` integration for power source and battery telemetry
- `hwmon` integration for temperatures and fan RPMs
- optional multi-metric `nvidia-smi` telemetry with deterministic GPU selection and a slower cached refresh cadence
- `asusd` integration for:
  - ASUS platform profile read/write
  - battery charge-limit read/write
- `supergfxd` integration for:
  - GPU mode read/write
  - reboot/logout hints
- keyboard backlight brightness via sysfs
- ASUS Aura/RGB through the exact asusd 6.3.8-6.4.0 contract and the allow-listed G615JMR target's
  single-target RGB protocol
- fan monitoring and safe fan controls for supported ASUS/Linux hardware
  - dynamic 0..N fan telemetry
  - recognized ASUS WMI eight-point curves, with Apply limited to reviewed support records through direct or typed privileged writes
  - Auto/BIOS restore and root-owned recovery marker
  - generic manual percentage, RPM-target, and boost writes deliberately unsupported
  - sync state/API/UI present, but not operational for the verified curve backend
- CPU telemetry and generic Linux CPU controls
- memory, swap, PSI, zram, and top-process telemetry

### Current daemon API surface

The daemon already exposes:

- `GetCaps`
- `GetState`
- `GetTelemetry`
- `GetCpuCaps`
- `GetCpuTelemetry`
- `GetCpuDiagnostics`
- `GetSetupStatus`
- `GetPrivilegedStatus`
- `GetFanCaps`
- `GetFanState`
- `GetFanCurves`
- `GetConfiguration`
- `SetConfiguration`
- `ResetConfiguration`
- profile list/get/create/update/delete methods
- `PauseAutomation`
- `ResumeAutomation`
- `SetLighting`
- `SetProfile`
- `SetGpuMode`
- `SetBatteryLimit`
- CPU control setters
- policy-authorized fan control setters and separately constrained Auto restore

See [DBUS_API.md](DBUS_API.md) for the current details.

### Current UI surface

The UI currently ships these pages:

- Dashboard
- CPU
- GPU
- Battery
- Memory
- Lighting
- Cooling
- Setup & Access
- Settings
- Diagnostics
- About

The tray currently supports:

- open main window
- open GPU page
- profile selection
- GPU mode selection
- About
- Quit
- close-to-tray window behavior with an explicit full-exit path

### v0.5.0 integrated experience

- Storage includes a verified read-only partition map and operation previews; storage execution remains disabled.
- Diagnostics can save a redacted Markdown report to a private, exclusive new file.
- Settings can export persisted configuration as a private, new-file-only TOML backup. It does not restore or apply settings, and preserved unknown fields may contain sensitive data.
- Dashboard CPU package power and GPU utilisation history, Battery design/full-charge capacity, tray page navigation, and application-local shortcuts/help are implemented.
- Update checks present validated release metadata and remain manual; automatic executable replacement remains disabled.

## In Progress or Still Evolving

These areas are real and useful today, but they are not yet fully mature.

### `asusd` coverage

Current status:

- profile and battery-limit support are implemented

Still evolving:

- richer capability probing
- broader Aura/RGB device and asusd-version coverage
- full alignment between daemon capability flags and underlying ASUS interfaces

### `supergfxd` coverage

Current status:

- current mode read/write works
- supported mode probing works
- UI choices use the backend-reported supported modes
- pending/logout/reboot/unsafe transition states are explicit
- missing service and external authorization failures remain distinct from root-helper access

Still evolving:

- richer backend-specific application-busy detail when future supergfxd APIs expose it

### CPU controls

Current status:

- generic Linux CPU telemetry and several control actions are implemented

Still evolving:

- permissions model for write access
- UX around partial or read-only control availability
- continued extraction of page constructors from the UI bootstrap; shell, theme, reusable widgets, and fan drawing are already separate modules

### Diagnostics

Current status:

- diagnostics page exists
- CLI diagnostics exist
- daemon exposes capability and CPU diagnostics data
- `rog-helper issue-report` exports a copy-friendly, default-redacted report from an explicit
  diagnostic allow-list

Still evolving:

- clearer operator-facing docs
- better hardware coverage reporting

### Documentation and release polish

Current status:

- major docs now describe the real implementation
- the release flow now has shared package metadata, `.deb` packaging, a prefix-friendly tarball, desktop metadata, session DBus activation, and checksum generation

Still evolving:

- hardware support tracking
- broader install validation
- broader cross-distro AppImage runtime validation

## Planned, Missing, or Pending Validation

These areas are missing, incomplete, or implemented narrowly but still blocked on validation.

### Fan curves

Implemented narrowly in code:

- exact ASUS WMI CPU/GPU/Mid mapping and eight-point validation
- staged writes, per-value readback, enable-last behavior, Auto rollback, and typed PolicyKit fallback
- capability-driven Cooling UI with raw-preserving Import Current, explicit draft provenance,
  eight-point Quiet/Balanced/Performance drafts, Reset Draft, Apply, and separate Restore Auto

Research outcome:

- fan hysteresis remains unsupported because current mainline Linux and asusctl/asusd expose no
  verified ASUS hysteresis ABI; no proprietary Windows method or software thermal loop is used

Still missing:

- supervised physical validation of apply, rollback, helper recovery, suspend/resume, and firmware ownership
- complete recovery-marker startup/residency/shutdown lifecycle tests; deterministic injected
  readback-mismatch, partial-write, and rollback-failure coverage is implemented
- automatic application of saved semantic per-fan curves; profile storage and the local eight-point
  editor are implemented, but saved curves remain inert
- safe atomic multi-fan apply semantics
- an independently verified asusd curve contract; generic hwmon formats remain unsupported

### Auto mode and policy automation

Implemented as an opt-in daemon-owned policy runtime:

- versioned AC/Battery preset rules, optional lower/upper Battery thresholds, optional explicitly
  selected recovery preset, disabled by default
- stable-source debounce, duplicate suppression, persistent manual override, and explicit Resume
- automatic application is limited to asusd platform profile and asusd/direct-writable battery limit
- PolicyKit-requiring, fan, lighting, and GPU changes are skipped; GPU remains manual because it may require logout/reboot
- runtime reports per-component applied, unchanged, skipped, failed, and blocked results

Recovery behavior is opt-in: at the upper threshold, automation selects only the explicitly
configured recovery preset. If none is selected, the policy reports a no-write outcome and never
infers that the AC preset is intended. Existing lower-threshold-only configuration keeps its
one-way activation behavior. Automatic hardware writes remain disabled until per-operation safety
checks, per-component readback confirmation, and three-attempt backoff are implemented. The
runtime retry path is present but remains unreachable while the safety write gate is false; physical
transition, consistency, and resume validation are still required before changing that gate.

### Aura / RGB lighting

Implemented narrowly:

- exact `xyz.ljones.Asusd` 6.3.8-6.4.0 Aura ABI matching
- exact G615JMR target `0b05:19b6` native HID effect encoding and privileged transport
- backend priority/conflict suppression, duplicate/rate protection, root-only alias, capability
  gating, and sysfs brightness fallback

Still missing:

- physical validation on the G615JMR target (native HID has no reliable state readback)
- broader ASUS models, product IDs, descriptors, interfaces, and future asusd contracts
- ARGB, independently addressable zones, per-key RGB, and power states unless a future backend
  proves those capabilities

See `AURA_BACKEND_DISCOVERY.md` for the exact evidence and safety boundary.

### Persistent configuration

Implemented:

- versioned XDG `config.toml` with daemon-authoritative writes
- atomic replacement, safe defaults, field-level validation, future-field tolerance, and legacy
  `ui.toml` migration
- dedicated Settings page for lifecycle and dashboard preferences
- inert preferred charge limit, last manual profile, and fan-sync preference
- named profile presets with create, duplicate, rename, update, and confirmed delete
- semantic platform-profile and charge-limit preferences, plus versioned fan-curve/lighting fields
- profile CRUD over session DBus with atomic persistence only; profile saving never applies hardware
- confirmed reset to defaults

Remaining limitations:

- automation applies only the approved platform-profile and battery-limit subset
- persisted fan and lighting settings require live capability validation and remain skipped by automation

### Typed daemon API payloads

Planned but missing:

- a more strongly typed contract between daemon and UI

Current state:

- the daemon uses string-keyed `a{sv}` payloads

### Linux-native convenience controls

Status after Prompt 07:

- manual internal-display refresh discovery/control through X11 RandR only; Wayland and
  AC/Battery switching remain unavailable until a reliable session-bound contract exists
- desktop-owned shortcut bindings to semantic CLI actions; no global shortcut registration or input capture
- keyboard timeout remains unavailable: no hardware timeout ABI was found, and software idle
  behavior is omitted to avoid conflict with desktop power management

## Priorities

The original dependency-ordered plan is retained as a historical baseline in
[IMPLEMENTATION_PRIORITY.md](IMPLEMENTATION_PRIORITY.md). Current priorities are supervised
validation of the narrow fan/Aura contracts, broader package and hardware evidence, and extending
only those profile/automation categories that have a verified non-interactive backend. Save-only
profiles, limited opt-in automation, manual X11 refresh control, and semantic desktop shortcut
commands are already implemented.

## Suggested Labels

Type:

- `type:bug`
- `type:feature`
- `type:chore`
- `type:docs`

Area:

- `area:ui`
- `area:daemon`
- `area:providers`
- `area:core`
- `area:packaging`
- `area:ci`

Feature:

- `feature:telemetry`
- `feature:profiles`
- `feature:fans`
- `feature:gpuswitch`
- `feature:battery`
- `feature:lighting`
- `feature:automation`
- `feature:diagnostics`
- `feature:cpu`
- `feature:memory`

Priority:

- `prio:P0`
- `prio:P1`
- `prio:P2`

State:

- `status:blocked`
- `status:needs-hw-logs`
- `status:needs-design`

Community:

- `good first issue`
- `help wanted`
