# DBus API

Storage adds read-only `GetStorageState() -> a{sv}` and
`GetStorageDiagnostics() -> a{sv}`. Both return `status`, `sampled_at_ms`, and
`drives`; the latter also includes detailed health attributes. Neither accepts
a device path. Missing optional fields mean unavailable, and the additive
methods retain API epoch 1. Volume rows keep physical partition `size_bytes`
separate from optional filesystem `filesystem_size_bytes`, `used_bytes`, and
`available_bytes`. See [Storage Management](STORAGE_MANAGEMENT.md).

Stage 2 adds an optional `topologies` array to each drive in both read-only
responses. Each row describes one verified block namespace with `namespace`,
`capacity_bytes`, `table_type`, `status`, `logical_block_size`,
`physical_block_size`, `read_only`, `removable`, `protection`, `partitions`, and
`unallocated_extents`. Partition rows carry opaque `id`, `name`, `number`,
`start_bytes`, `length_bytes`, optional `partition_type`, `filesystem`, `label`,
`mount_points`, `protection`, and `protection_reason`. Extent rows contain
`start_bytes` and `length_bytes`. Missing optional fields and an `uncertain`
status must not be interpreted as safe geometry. The array is additive; older
clients can continue reading `volumes` and telemetry.

Stage 3 adds `PlanStorageOperation(request_json: s) -> plan_json: s` on the
session daemon. The JSON request is `StorageOperationRequest` with `intent`,
`drive_id`, `namespace`, optional `partition_id`, `expected_capacity_bytes`,
and optional `expected_start_bytes` and `expected_length_bytes`. The intent is
one of `create_partition`, `delete_partition`, `format_filesystem`,
`resize_partition`, `repair_filesystem`, `mount`, or `unmount`. The JSON response
is `StorageOperationPlan` with `intent`, `drive_id`, `namespace`, optional
`partition_id`, `capability` (`blocked` or `preview_only`), `blockers`,
`authorization` (`not_applicable` or `required_for_execution`), and `summary`.
The daemon rejects malformed requests and requests longer than 4096 bytes.
Planning refreshes target evidence and never authorizes or executes an action.
`preview_only` is not permission to mutate storage. See
[Storage Management](STORAGE_MANAGEMENT.md) for the safety boundary.

Stage 4A adds `ExecuteStorageOperation(request_json: s) -> result_json: s`,
but the daemon currently returns a structured disabled result for valid
mount/unmount requests; it does not invoke PolicyKit or UDisks2. The GTK
execution controls are insensitive. Read-only previews remain available.
The request is a separate `StorageExecutionRequest` object containing `target`
with the Stage 3 identity and expected geometry fields. Only `mount` and
`unmount` are accepted. A client cannot submit a device path, UDisks2 object
path, PolicyKit actor, or preview plan. The dormant execution design obtains
the caller from the session D-Bus message, requires a process descriptor from
the bus credentials, independently validates the target, requests the
operation-specific PolicyKit action for that actor, then validates again
before UDisks2 use. Missing process credentials fail closed.
The response is `StorageExecutionResult`: `outcome` (`succeeded`, `failed`,
`denied`, `cancelled`, or `uncertain`), `message`, and `mount_points`.
`succeeded` would require fresh mount-state readback. Malformed, oversized,
and unsupported requests fail before any backend call. The execution gate
stays disabled because final validation cannot atomically bind the UDisks2
target. See [Storage Management](STORAGE_MANAGEMENT.md) for restrictions.

This document describes the current session-DBus API exported by `rog-helperd`.

The implementation lives in `crates/rog-daemon/src/main.rs`. The UI client proxy lives in `crates/rog-ui/src/main.rs`.

## Identity

- Bus name: `io.github.roghelper.Daemon`
- Object path: `/io/github/roghelper/Daemon`
- Interface: `io.github.roghelper.Daemon1`

The Rust daemon methods are implemented as snake_case functions, but the DBus-visible methods use PascalCase names such as `GetState` and `SetProfile`.

## Design Notes

The current daemon API uses string-keyed `a{sv}` dictionaries for most responses.

Benefits:

- easy to extend with optional fields
- backward-compatible growth without custom DBus structs

Tradeoffs:

- daemon and UI must agree on string keys
- payload decoding is manual
- external clients do not get a generated strongly typed schema

To reduce drift without changing the public format, daemon encoders and UI decoders now share the
high-risk wire-key constants from `rog-core::dbus_keys`, and the UI uses lossless helpers that keep
missing or wrongly typed optional values absent. The audited daemon/UI/CLI/default mapping is in
[DBUS_CONTRACT_MAP.md](DBUS_CONTRACT_MAP.md).

This is the current design, not a placeholder.

### Schema ownership and compatibility policy

`rog-core::dbus_keys` owns stable wire-key names and the session API epoch;
`rog-daemon` owns serialization and authoritative capability reports; `rog-ui` owns lossless
decoding into presentation models. Shared typed core models describe contracts where useful, but
the existing D-Bus signatures remain the public source of truth. The privileged system-bus API has
its own version and is not part of the session API epoch.

`DAEMON_API_VERSION` is a compatibility epoch, independent of the configuration-file version and
privileged API version. `GetDaemonInfo` reports that epoch, package version and build identity. Session API epoch 2 marks the fan safety-routing contract; clients must reject a v1 daemon rather than assume its Auto method has the guarded semantics. The bundled UI
treats a missing, malformed, mismatched, or unsupported identity as stale and does not present the
service as ready. Session API epoch 2 marks the fan safety-routing contract; clients must reject a v1
daemon rather than assume its Auto method has the guarded semantics. Other clients can continue using unchanged method signatures during an additive
change and ignore unfamiliar map keys. Optional additive `a{sv}` fields do not change the epoch;
absent or wrongly typed values decode as unavailable, and absent capability fields never mean
supported. Unknown fields must not be used to infer support or authorize a write.

There is no general mixed-build negotiation for the bundled UI: its exact package-version and
build-ID check is a stale-process safety check. External clients that do not use `GetDaemonInfo` may continue to
use unchanged signatures, but that does not promise compatibility for an older bundled UI with a
newer daemon.

Additive fields keep the current key and type contract. Removing a field, changing its wire type,
or changing its meaning requires a reviewed migration plan before code changes; increment the API
epoch and keep the old field/signature available while supported clients migrate. For an
incompatible contract, introduce a parallel interface/version, migrate clients, and remove the old
contract only after a reviewed support window. Rollback restores the previous producer while
retaining additive fields; it must not require a configuration rewrite or apply hardware controls.
No public wire change is part of this policy/documentation change.

## Methods

### Configuration

- `GetConfiguration() -> s`
  - returns the current normalized, versioned TOML configuration
- `SetConfiguration(s) -> ()`
  - validates and atomically persists a complete configuration replacement
  - updates preferences only; it never invokes a hardware setter
- `ResetConfiguration() -> s`
  - atomically replaces the canonical file with safe defaults and returns normalized TOML
- `ListProfiles() -> a(ss)`
  - returns saved profile ID/name pairs only
- `GetProfile(s id) -> s`
  - returns one semantic profile as TOML; the storage path is never exposed
- `CreateProfile(s name, s settings_toml) -> s id`
  - validates and creates a named profile with a daemon-generated stable ID
- `UpdateProfile(s id, s profile_toml) -> ()`
  - validates a complete profile replacement; the profile ID cannot be changed
- `DeleteProfile(s id) -> ()`
  - removes the preset only and clears a preferred-profile reference if present

The daemon is the only runtime writer of `config.toml`. The UI reads the file directly only during
early startup so start-minimized behavior is known before the DBus connection is ready.

Named profiles live in the same versioned XDG `config.toml` as existing preferences. Their profile
and fan-curve schema versions are independent of the top-level config version. Fan targets are
semantic CPU/GPU/Mid roles and curves must contain exactly eight safe points with provenance; a
stored curve is not evidence of current hardware support. Lighting stores semantic effect labels
and colors, not backend packets. Unknown profile fields and future top-level config versions are
retained through read/serialize cycles. All profile methods are storage-only; they never call
hardware setters, request PolicyKit authorization, or activate automatic policy.

Automation preferences use the same version-3 XDG configuration. Rules are opt-in and disabled by
default. The daemon requires a fresh physical battery sample and five seconds of stable source and
threshold dwell. An optional upper threshold selects only its explicitly configured recovery preset
while still on battery; without that preset, it reports a no-write outcome instead of falling back
to the AC preset. Existing lower-threshold-only rules retain their one-way behavior. Inside the
hysteresis band, a known session target is held, while restart/resume leaves the target unknown
until a threshold boundary is stably reached. Manual hardware actions persist a pause until
`ResumeAutomation`. Automatic hardware writes are currently disabled pending transition, consistency,
and resume verification. The existing `a{sv}` automation status adds optional component maps with
state and detail; the legacy component summary and all public method signatures remain available.
See `BATTERY_AUTOMATION.md` for the transition table and evidence limits.

| DBus method | Arguments | Response | Notes |
| --- | --- | --- | --- |
| `GetDaemonInfo` | none | `a{sv}` | Read-only daemon API/package identity used to detect a stale user-session process after upgrade |
| `GetConfiguration` | none | `s` | Returns normalized versioned TOML |
| `SetConfiguration` | `s` TOML | none | Validates and atomically persists preferences without applying hardware controls |
| `ResetConfiguration` | none | `s` | Resets the canonical configuration and returns normalized defaults |
| `ResumeAutomation` | none | `()` | Clears the persisted manual-override pause and reevaluates the current stable power rule |
| `PauseAutomation` | none | `()` | Persists a manual override until explicit resume; performs no hardware action |
| `GetProfileChoices` | none | `as` | Reads only choices advertised by the active asusd provider; empty means unavailable |
| `ListProfiles` | none | `a(ss)` | Lists profile IDs and names without hardware state or storage paths |
| `GetProfile` | `s` ID | `s` TOML | Returns one saved semantic profile |
| `CreateProfile` | `s` name, `s` settings TOML | `s` ID | Creates a profile; persists configuration only, never applies hardware |
| `UpdateProfile` | `s` ID, `s` profile TOML | none | Saves a validated profile draft; immutable ID and case-insensitive unique name |
| `DeleteProfile` | `s` ID | none | Deletes only the stored profile; no hardware action |
| `GetCaps` | none | `a{sv}` | Returns the top-level device capability map |
| `GetState` | none | `a{sv}` | Returns combined daemon state, including nested automation state/result/explanation fields |
| `GetTelemetry` | none | `a{sv}` | Returns the current telemetry snapshot |
| `GetCpuCaps` | none | `a{sv}` | Returns CPU capability summary |
| `GetCpuTelemetry` | none | `a{sv}` | Returns CPU telemetry snapshot |
| `GetCpuDiagnostics` | none | `s` | Returns formatted text diagnostics for CPU support and state |
| `GetSetupStatus` | none | `a{sv}` | Runs bounded, read-only service/API and permission readiness checks |
| `GetPrivilegedStatus` | none | `a{sv}` | Bounded optional-helper, compatibility, PolicyKit, authorization, and category diagnostics |
| `GetFanCaps` | none | `a{sv}` | Returns fan capability summary |
| `GetFanState` | none | `a{sv}` | Returns dynamic fan inventory, mode, sync, boost, and diagnostics |
| `GetFanCurves` | none | `a{sv}` | Returns read-only current curves for structurally recognized ASUS WMI channels; never prompts, writes, or implies physical validation |
| `SetLighting` | `a{sv}` | `()` | Prefers verified asusd Aura, then the allow-listed G615JMR target through the typed helper, then sysfs brightness |
| `SetProfile` | `s` | `()` | Uses `asusd` when available |
| `SetGpuMode` | `s` | `()` | Uses `supergfxd` when available |
| `SetBatteryLimit` | `t` (`u64`) | `()` | Prefers asusd; otherwise uses one validated standard power-supply threshold, direct before helper |
| `SetCpuTurbo` | `b` | `()` | Generic CPU sysfs backend |
| `SetCpuPowerMode` | `s` | `()` | Generic CPU sysfs backend |
| `SetCpuGovernor` | `s` | `()` | Generic CPU sysfs backend |
| `SetCpuEpp` | `s` | `()` | Generic CPU sysfs backend |
| `SetCpuFreqLimits` | `tt` (`u64`, `u64`) | `()` | `0` means “leave unset / no value” for each side |
| `SetCpuCoreOnline` | `tb` (`u64`, `bool`) | `()` | Generic CPU sysfs backend |
| `SetFanAuto` | `s` | `()` | Uses only narrowly mapped ASUS WMI reset channels; empty string means all safely mapped channels |
| `SetFanManualPercent` | `st` (`string`, `u64`) | `()` | Reserved for a verified backend; generic hwmon candidates are rejected |
| `SetFanRpmTarget` | `st` (`string`, `u64`) | `()` | Reserved for a verified backend; generic `fanN_target` candidates are rejected |
| `SetFanCurve` | `sa{sv}` | `()` | Re-evaluates exact runtime identity against the approved physical-write policy, validates the eight-point curve, then uses the authorized direct endpoint or typed privileged fallback; production records are currently empty |
| `SetFanSync` | `b` | `()` | Compatibility state only; not advertised on the current curve-only backend |
| `SetFanBoost` | `stt` (`string`, `u64`, `u64`) | `()` | Compatibility method; currently rejects because no verified manual-percent backend exists |

`GetCaps.control_privilege_matrix` is additive and capability-driven. Each row exposes
`feature_supported`, `mapping_verified`, `telemetry_available`, `direct_writable`,
`privileged_helper_ready`, `authorization_state`, `can_apply`, and a stable `reason` code. Older
support/access keys remain during compatible evolution.

Fan telemetry rows add `stable_id`, `source`, `sampled_at_ms`, `freshness`,
`telemetry_available`, and `telemetry_reason`. Fan-state rows mirror source/timestamp/freshness/reason.
A numeric zero is a valid fresh sample; consumers must not reuse it after the freshness window.
| `ResetFansToAuto` | none | `()` | Routine request is a no-write only when all three recognized ASUS channels report driver Auto; if recovery is armed the helper dispatches marker-scoped emergency recovery; otherwise unsafe reset scope fails closed |

### `GetDaemonInfo` Response

The identity map contains `api_version` (`t`), `package_version` (`s`) and `build_id` (`s`). The UI
compares all three with its compiled contract before presenting the installation as ready. A
missing build identity or a same-version build mismatch is stale. If an older but responsive
daemon does not implement this method, or any value differs, Setup & Access offers a
current-user `Restart Service` action. That action uses the user systemd manager; it does not run as
root, request PolicyKit authorization, or replace session D-Bus activation.

## `GetCaps` Response

`GetCaps` returns a top-level `a{sv}` map with the following current keys:

- `has_profiles` -> `bool`
- `has_fan_curves` -> `bool`
- `has_fan_reading` -> `bool`
- `has_fan_manual_percent` -> `bool`
- `has_fan_manual_rpm_target` -> `bool`
- `has_individual_fan_control` -> `bool`
- `has_fan_sync_control` -> `bool`
- `has_fan_boost` -> `bool`
- `fan_count` -> `t`
- `fan_backend` -> `s`
- `has_charge_limit` -> `bool`
- `battery_limit_backend` -> `s` (`asusd`, `power_supply_sysfs`, or `none`)
- `battery_limit_direct_write` -> `bool`
- `battery_limit_privileged_write` -> `bool`
- `battery_limit_authorization` -> `s`
- `has_gpu_modes` -> `bool`
- `gpu_backend` -> `s` (`supergfxd` or `none`)
- `gpu_supported_modes` -> `as`, populated from the live supergfxd allow-list
- `gpu_external_authorization` -> `s` (`external_service`, `denied_by_supergfxd`, or `unavailable`)
- `gpu_switch_state` -> `s` (`unknown`, `ready`, `pending`, `logout_required`, `reboot_required`, `unsafe`, or `unavailable`)
- `gpu_switch_hint` -> `s`
- `has_aura` -> `bool`
- `has_kbd_backlight` -> `bool`
- `requires_logout_for_gpu_switch` -> `bool`
- `requires_reboot_for_gpu_switch` -> `bool`
- `profile_access_status` -> `s`
- `profile_access_reason` -> `s`
- `charge_limit_access_status` -> `s`
- `charge_limit_access_reason` -> `s`
- `gpu_mode_access_status` -> `s`
- `gpu_mode_access_reason` -> `s`
- `kbd_backlight_access_status` -> `s`
- `kbd_backlight_access_reason` -> `s`
- `endpoints` -> `as`
- `notes` -> `as`
- `control_privilege_matrix` -> array of `a{sv}` rows; each row includes `operation`,
  `supported`, `current_backend`, `access`, `requires_privilege`, `existing_system_daemon`,
  `direct_user_write`, `privileged_fallback_appropriate`, `security_risk`, and
  `implementation_decision`

Important note:

- `has_aura` is `true` only when the daemon selects a verified asusd or native Aura/RGB backend. `has_kbd_backlight` means brightness support and does not imply RGB. `has_fan_curves` indicates a recognized curve interface/readback; `fan_curve_writable` separately reports a verified write route and does not itself imply physical validation or Apply authorization.
- `has_fan_reading` is `true` when at least one current fan RPM reading is available. `GetTelemetry.fan_rows` may still include detected fan inputs whose current RPM is unavailable.
- The `*_access_status` fields use `available`, `unsupported`, `missing_backend`, `permission_denied`, `temporarily_unavailable`, or `unknown`.
- The paired `*_access_reason` fields are short human-readable explanations intended for UI status text and troubleshooting summaries.

## `GetState` Response

`GetState` returns a top-level `a{sv}` map that currently includes:

- `caps` -> nested `a{sv}` capability map
- `telemetry` -> nested `a{sv}` telemetry map
- `warnings` -> `as`
- `cpu_caps` -> nested `a{sv}` CPU capability map
- `cpu` -> nested `a{sv}` CPU telemetry map
- `fan_caps` -> nested `a{sv}` fan capability map
- `fan_state` -> nested `a{sv}` fan state map
- `lighting_diagnostics_summary` -> `s`
- `lighting_diagnostics_details` -> `s`
- `automation` -> nested `a{sv}` policy status map

The automation map contains `state`, `explanation`, and `last_result` strings, plus optional
`last_transition_ms` (`t`) and `profile_id` (`s`). States are `disabled`, `monitoring`, `applying`,
`manual_override`, `blocked`, or `error`; results retain partial-failure and skipped-field explanations.

Optional keys:

- `lighting` -> nested `a{sv}` lighting map
- `profile` -> `s`
- `gpu_mode` -> `s`
- `battery_limit` -> `t`

This is the main fetch path used by the current UI.

## `GetSetupStatus` Response

`GetSetupStatus` returns structured readiness data for the Setup & Access page:

- `checked_at_ms` -> `t`
- `dependencies` -> array of maps containing `kind`, `state`, `summary`, `required_for`, and advanced `evidence`
- `permissions` -> array of maps containing `kind`, `state`, `summary`, and advanced `paths`
- `issues` -> array of maps containing `severity`, `title`, `summary`, and safe human-readable `guidance`

Dependency states are `connected`, `ready`, `not_available`, `inactive`, `unreachable`,
`not_relevant`, or `unknown`. Permission states are `writable`, `read_only`, `unsupported`,
`unavailable`, or `unknown`. Probes are bounded and unprivileged; this method performs no repair,
installation, or permission change.

### Privileged status map

`GetPrivilegedStatus` keeps all system-bus access inside `rog-helperd`. Its keys are:

- `privileged_helper_installed` -> `b`
- `privileged_helper_reachable` -> `b`
- `privileged_helper_compatible` -> `b`
- `privileged_helper_version` -> `s` (empty when unavailable)
- `polkit_available` -> `b`
- `authorization_backend` -> `s` (`polkit` or `unavailable`)
- `authorization_state` -> `s` (`authorized`, `denied`, `unavailable`, or `not_checked`)
- `privileged_categories_available` -> `as`

Missing, stopped, policy-blocked, and incompatible helpers are returned as status values rather
than daemon startup failures.

## Privileged system API

`rog-helper-privileged` exports a separate system-bus interface:

- Bus name: `io.github.roghelper.Privileged`
- Object path: `/io/github/roghelper/Privileged`
- Interface: `io.github.roghelper.Privileged1`
- API version: `4` (version 2 added path-free Aura effects; version 3 added marker-gated fan Auto
  recovery; version 4 distinguishes guarded routine Auto requests from marker-scoped recovery)

| DBus method | Arguments | Response | Notes |
| --- | --- | --- | --- |
| `Ping` | none | `b` | Reachability only |
| `GetVersion` | none | `s` | Package version |
| `GetCapabilities` | none | `(u, as)` | API version and implemented privileged categories: `cpu`, `battery`, `fans`, and `lighting` |
| `CanPerform` | PolicyKit action `s` | `b` | Non-interactive diagnostic check; rejects actions outside the five-item allow-list and never prompts |
| `SetCpuTurbo` | `b` | `()` | Validated turbo toggle |
| `SetCpuPowerMode` | `s` | `()` | Validated preset mapped to detected governor/EPP choices |
| `SetCpuGovernor` | `s` | `()` | Value must be in every affected policy's detected allow-list |
| `SetCpuEpp` | `s` | `()` | Value must be in every affected policy's detected allow-list |
| `SetCpuFrequencyLimits` | `tt` | `()` | MHz limits; zero means omitted; bounds and ordering are validated |
| `SetCpuCoreOnline` | `tb` | `()` | Validated logical CPU ID; boot CPU 0 cannot be offlined |
| `SetFanAuto` | `s` | `()` | Routine request is no-write only when CPU, GPU, and Mid all report driver Auto; when recovery is armed it dispatches marker-scoped recovery; otherwise unsafe reset scope fails closed |
| `SetFanCurve` | `sa(yy)` | `()` | Semantic eight-point ASUS WMI curve; custom Apply requires a current `verified_write` hardware-policy decision |
| `ResetFansToAuto` | none | `()` | Same guarded routine/no-write and marker-recovery dispatch as `SetFanAuto`; no independent firmware confirmation |
| `RecoverFansIfArmed` | none | `()` | No-prompt fail-safe: checks `fans.recover`, acts solely on root-owned armed semantic IDs in an active local session, and can only restore Auto |
| `GetFanGuardianStatus` | none | `(b s b t s)` | Non-authorizing helper-local guardian availability, state, marker presence, bounded recovery attempts, and last result; availability means code is present, not that telemetry or physical validation is ready |
| `SetKeyboardBacklightBrightness` | `t` | `()` | Validated level for the internally discovered canonical ASUS WMI keyboard LED |
| `SetAuraEffect` | `sssss` | `b` | High-level mode, primary RGB, secondary RGB, speed, and direction; returns `false` when an identical request for the same device generation is suppressed |
| `SetBatteryChargeLimit` | `t` | `t` actual value | Validates 20..=100, discovers one exact Battery threshold internally, writes, and returns readback |

Fan recovery marker replacement is atomic and durably synced. The helper remains resident while the
marker is armed, `RuntimeDirectoryPreserve=yes` retains it across service restart and stop/start, and
recovery clears it only after every recorded channel reaches Auto. If any channel is absent or fails,
the exact recorded set remains armed for a later retry.

`SetAuraEffect` accepts no path, device number, report/command ID, zone, or bytes. The helper
re-discovers exactly one allow-listed `0b05:19b6` interface, verifies the G615JMR target's `G615JM`
DMI prefix,
`asus` driver, report descriptor hash and report shape, opens only `/dev/rog-helper-aura`, and
rechecks the open file descriptor before writing. An active asusd owner suppresses native HID.

The helper does not expose generic file, sysfs, HID, USB, process, command, or shell methods. Write methods
use specific schemas and return stable sanitized errors: `not_authorized`,
`not_supported`, `invalid_input`, `hardware_unavailable`, `permission_denied`, `backend_failure`,
or `unexpected`.

Each write method derives its caller from the system-D-Bus message header and checks one fixed
category action against a PolicyKit `system-bus-name` subject. Caller identity and action IDs are
not accepted as write-method arguments. The shipped policy does not use retained authorization.

### Lighting map

When present, `lighting` includes:

- `backend` -> `s`, for example `asusd-aura`, `native-aura-hid`, or `sysfs-led`
- `backend_kind` -> `s`, canonical backend identifier
- `device` -> `s`, for example `aura-dbus:<service>:<path>:<interface>` detail or the sysfs LED name
- `brightness` -> `t`
- `max_brightness` -> `t`
- `mode` -> `s`, when reported
- `supported_modes` -> `as`
- `supports_brightness` -> `b`
- `supports_modes` -> `b`
- `supports_rgb` -> `b`
- `supports_argb`, `supports_zones`, `supports_per_key` -> `b`
- `rgb_hex` -> optional `s` in `#RRGGBB` form
- `secondary_rgb_hex` -> optional `s` in `#RRGGBB` form
- `supports_speed` -> `b`
- `supported_speeds` -> `as`
- `speed` -> optional `s`
- `supported_directions` -> `as`
- `direction` -> optional `s`
- `supported_zones` -> `as`
- `active_zone` -> optional `s`
- `apply_outcome` -> optional `s`: `verified`, `accepted_no_readback`, or a failure/forward-compatible value
- `can_set` / `writable` -> `b`
- `direct_writable` / `privileged_writable` -> `b`
- `authorization_required` -> `b`
- `authorization` -> `s`, such as `not_required`, `not_checked`, `authorized`, `denied`, or `unavailable`
- `privileged_helper_installed` -> `b`
- `privileged_helper_reachable` -> `b` (includes successful system-bus activation)
- `privileged_helper_compatible` -> `b`
- `polkit_available` -> `b`
- `privileged_lighting_category_available` -> `b`
- `write_path_ready` -> `b`: at least one direct or approved typed privileged lighting write path is ready
- `status` -> `s`, such as `available`, `rgb_not_exposed`, `rgb_unsupported`, or `backend_error`
- `last_action` -> optional `s`: stable human-readable summary of the last submitted lighting action
- `last_error` -> optional `s`
- `diagnostics_summary` -> `s`
- `diagnostics_details` -> `s`
- `fallback_reason` -> optional `s`
- `unavailable_reason` -> optional `s`
- `permission_warning` -> optional `s`

The diagnostics detail string is a copyable report headed `Keyboard Lighting / RGB Diagnostics`.
It includes the selected backend, sysfs LED paths, brightness read/write state, asusd services and
interfaces found through introspection, exact candidate brightness/mode/RGB/speed/zone method and
property signatures, whether a verified contract matched, fallback reasons, and recommended next
actions.

### Fan state map

`fan_state` includes:

- `fan_caps` -> nested capability map
- `fans` -> array of nested fan maps
- `mode` -> `s`: `auto`, `manual_percent`, `manual_rpm_target`, `curve`, `full_speed_boost`, `read_only`, or `unsupported`
- `sync_enabled` -> `b`
- `last_action` -> optional `s`
- `active_boost_fan_id` -> optional `s`
- `active_boost_until_ms` -> optional `t`
- `active_curve_summary` -> optional `s`
- `warnings` -> `as`

Its nested `fan_caps` map adds these read-only discovery keys without renaming existing keys:

- `fan_curve_readable` -> `b`: at least one supported curve layout was completely readable
- `fan_curve_writable` -> `b`: custom Apply is currently authorized by an exact approved support
  record and a ready write route; ABI detection or endpoint writability alone leaves this false
- `fan_mapping_confidence` -> `s`: `unknown`, `heuristic`, or `hardware_label`
- `endpoints`, `notes`, `warnings` include read-only candidate-path evidence

Fan policy diagnostics distinguish `curve_abi_detected`, `fan_curve_readable`, `backend_writable`,
`helper_ready`,
`privileged_write` (helper readiness), `physical_validation_recorded`,
`custom_curve_authorized`, and `recovery_available`. `write_support_state` is one of `read_only`,
`unverified`, `unsupported`, or `verified_write`; `write_support_reason` and
`write_support_explanation` state why Apply is blocked. Consumers must default missing policy fields
to fail-closed values. When an exact approved record matches, optional `minimum_duty_percent`,
`minimum_temperature_c`, `maximum_temperature_c`, `high_temperature_c`,
`high_temperature_minimum_duty_percent`, `terminal_temperature_c`, `terminal_duty_percent`,
`minimum_active_rpm`, `sensor_minimum_temperature_c`, and `temperature_sensor_id` expose that
record's curve and guardian envelope. The sensor floor is hardware-specific evidence used to reject
invalid low readings; it is not inferred from a universal temperature range.
They are absent when the policy is not physically validated; they are not generic ASUS defaults.

Each fan map includes:

- `id`, `index`, `label`, and `mapping_confidence`
- optional `current_rpm`, `min_rpm`, `max_rpm`, `current_percent`
- `controllable`
- `supports_manual_percent`
- `supports_manual_rpm_target`
- `supports_curve`
- `supports_auto`
- physical-write policy state, reason code/explanation, and the separate observed-ABI, readback,
  endpoint-writable, helper-ready, physical-validation, Apply-authorization, and recovery facts
- optional `curve_readback`, containing `source=backend_current`, `enable_mode`, eight converted
  `points`, and eight lossless `raw_pwm` values
- `rollback_available`
- `backend`
- `endpoints`, `notes`, `warnings`

Fan control methods return `InvalidArgs` for unsafe input and `NotSupported` when no approved support
record matches. The privileged helper repeats the policy check; PolicyKit success, candidate generic
hwmon files, and a successful capability probe never authorize a write.

`GetFanCurves` returns `supported`, `reason`, and `curves`. Each curve row contains `fan_id`,
`source`, `enable_mode`, `raw_pwm`, and `points`. The read uses no privileged method. Import Current
is a UI draft operation and never activates the curve; Reset Draft is local, while Restore Auto is
the separate typed recovery action.
`backend_current` identifies the readback origin only; it does not claim that firmware authored the
curve or that the values are immutable factory defaults.
Presets and hysteresis are not DBus hardware concepts: presets are local drafts and hysteresis is
unsupported because there is no verified Linux ASUS ABI.

## `GetTelemetry` Response

`GetTelemetry` returns the current `TelemetrySnapshot` encoded as a string-keyed `a{sv}` map.

Current telemetry keys are grouped below.

### Core telemetry keys

- `timestamp_ms`
- `cpu_temp_c`
- `gpu_temp_c`
- `gpu_usage_percent`
- `gpu_vram_used_bytes`
- `gpu_vram_total_bytes`
- `gpu_core_clock_mhz`
- `gpu_memory_clock_mhz`
- `gpu_power_w`
- `gpu_name`
- `gpu_uuid`
- `gpu_pci_bus_id`
- `gpu_index`
- `gpu_telemetry_provider`
- `gpu_telemetry_status`
- `gpu_temp_collected_at_ms` (optional collection timestamp for the GPU temperature value)
- `temps_c`
- `fans_rpm`
- `fan_rows`
- `thermal_sensors` (optional additive read-only sensor inventory)
- `thermal_history` (optional additive in-memory history summary)
- `thermal_diagnostics` (optional bounded advisory event list)

The optional GPU usage, VRAM, clock, power, and identity keys are best-effort values from the daemon-side `nvidia-smi` provider. The daemon selects the lowest reported NVIDIA GPU index deterministically (using PCI bus ID and UUID as tie-breakers), refreshes it every three seconds in one query, and caches the sample between one-second daemon ticks. Unsupported or `N/A` metrics are omitted individually. `gpu_temp_c` keeps its existing key and prefers the existing hwmon reading; NVIDIA temperature fills only a missing value. `gpu_temp_collected_at_ms` is additive and records the collection time of the source supplying that value; it does not claim hardware sample age. `gpu_telemetry_status` explains provider availability without making NVIDIA hardware mandatory.

`fans_rpm` is a flattened convenience map keyed by chosen display label and only includes rows that currently report an RPM value.

`fan_rows` is the authoritative dynamic fan-telemetry list. It may contain zero, one, or many rows depending on the platform. Rows are emitted in a deterministic order based on detected hwmon device and sysfs input path. Each row map currently includes:

- `hwmon_device`
- `hwmon_path`
- `input_path`
- optional `raw_label`
- `display_label`
- optional `rpm`

`thermal_sensors` is an optional list capped at 128 rows. Discovery examines at most 256 candidates per source class (hwmon and ACPI) and alternates classes when retaining the bounded output. Each row includes a stable provider identifier, original label, display name, component mapping, unit, provider, collection timestamp, availability, identity confidence, and optional value, last successful collection, hardware sample age, and diagnostic reason. Duplicate interfaces receive separate bounded IDs with low identity confidence. Unknown component mappings retain the source label and are not guessed. Missing or invalid values are omitted. The current sysfs sources do not supply hardware sample age, so successful collection does not imply a fresh physical sample.

`thermal_history` is an optional list capped at eight series. Each series contains `sensor_id`, additive `metric` (`temperature_celsius` or `fan_rpm`), retained-session min/max/average and sample/unavailable counts, plus up to four `windows` with `range_seconds` 60, 300, 900, or 3600. Each window contains its own statistics computed before downsampling and at most 60 timestamped `points`; a point without `value` is an explicit gap. A point may also set `break_before` when downsampling removed an unavailable interval between retained observations, so clients must not connect that point to its predecessor. History timestamps use the Linux boot-time clock (including suspend); they are ordering/window coordinates, not wall-clock report timestamps. History is held in daemon memory and clears on daemon restart. Missing `metric` and window-stat fields from older compatible daemons decode as temperature history with unavailable window statistics; unknown metrics are discarded by the UI. These additive fields do not change Session API v2 or add hardware write methods.

History admission is ordered: CPU/GPU temperatures, exact verified ASUS CPU/GPU/Mid fan semantic roles, then up to three user-selected additional thermal sensor IDs. Fan series IDs are `fan.rpm.asus-wmi:cpu`, `fan.rpm.asus-wmi:gpu`, and `fan.rpm.asus-wmi:mid`; they are created only from a unique matching `FanInfo` with `hardware_label` identity confidence. Generic `fan_rows` labels do not establish fan roles. `Some(0)` is a reported zero RPM; a missing or stale RPM is represented as a gap. User selections persist in the existing `thermal_history.selected_sensor_ids` configuration field and are validated on the existing `SetConfiguration` boundary. IDs are limited to 128 ASCII letters, digits, `.`, `_`, `:`, or `-`, must use a `hwmon:` or `thermal:` provider prefix, may not duplicate, and may not select primary or fan series. No new D-Bus method or privileged access is added.

`thermal_diagnostics` contains at most 64 recent advisory events. Events include boottime timestamp, source, severity, evidence, explanation, and limitations. Events describe observed sensor availability, fan telemetry availability, resume gaps, and temperature rises of at least 5 °C within a 60-second observation window. The temperature criterion is a trend indicator only; it is not a device limit or overheating diagnosis. No CPU/GPU thermal-throttling indicator is currently exposed by the reviewed providers, so the daemon does not infer throttling from clock changes.

### Power and battery keys

- `power_source`
- `battery_percent`
- `ac_online`
- `battery_state`
- `battery_health_percent`
- `battery_cycle_count`
- `battery_charge_power_w`
- `battery_discharge_power_w`
- `battery_time_to_empty_s`
- `battery_time_to_full_s`

### Memory and swap keys

- `mem_total_bytes`
- `mem_used_bytes`
- `mem_used_percent`
- `mem_available_bytes`
- `mem_free_bytes`
- `mem_cached_bytes`
- `mem_buffers_bytes`
- `mem_shared_bytes`
- `mem_anon_bytes`
- `swap_total_bytes`
- `swap_used_bytes`
- `swap_free_bytes`
- `swap_in_pages_per_s`
- `swap_out_pages_per_s`
- `zram_total_bytes`
- `zram_used_bytes`
- `zswap_enabled`

### PSI keys

- `psi_mem_some_avg10`
- `psi_mem_some_avg60`
- `psi_mem_some_avg300`
- `psi_mem_full_avg10`
- `psi_mem_full_avg60`
- `psi_mem_full_avg300`

### Additional memory breakdown keys

- `mem_active_bytes`
- `mem_inactive_bytes`
- `mem_dirty_bytes`
- `mem_writeback_bytes`
- `mem_slab_bytes`
- `mem_sreclaimable_bytes`
- `mem_sunreclaim_bytes`
- `mem_pagetables_bytes`
- `mem_kernelstack_bytes`
- `mem_mapped_bytes`

### Top-process keys

- `mem_top_processes`
- `mem_top_processes_rows`

`mem_top_processes_rows` is currently a list of row maps with:

- `user`
- `pid`
- `rss_bytes`
- `swap_bytes`
- `name`

## `GetCpuCaps` Response

`GetCpuCaps` returns a CPU capability map with these current keys:

- `has_cpufreq`
- `has_epp`
- `has_boost_toggle`
- `has_package_power`
- `policy_writable`
- `has_min_freq_limit`
- `has_max_freq_limit`
- `has_governor`
- `has_core_online`
- `scaling_driver`
- `cpu_count`
- `thread_count`
- `governor_choices`
- `epp_choices`
- `sysfs_paths`
- `control_access`

`policy_writable` is a coarse any-actionable summary. The source of truth for CPU write availability is `control_access`.

Count semantics:

- `cpu_count` is the detected physical-core count
- `thread_count` is the detected logical CPU / thread count

`control_access` is currently a list of row maps with:

- `kind` -> `boost` | `power_mode` | `governor` | `epp` | `freq_limits` | `core_online`
- `status` -> `available` | `authorization_required` | `authorization_denied` | `helper_missing` | `read_only` | `unsupported` | `missing_backend` | `permission_denied` | `temporarily_unavailable`
- `reason` -> string
- `direct_write` -> `b`
- `privileged_write` -> `b`
- `authorization` -> `not_applicable` | `not_required` | `required` | `authorized` | `denied` | `unavailable`
- `paths` -> list of row maps

Each `paths` row currently includes:

- `path`
- `readable`
- `writable`

## `GetCpuTelemetry` Response

`GetCpuTelemetry` returns the current CPU telemetry map.

Current keys:

- `timestamp_ms`
- `temp_c`
- `usage_percent`
- `avg_freq_mhz`
- `package_power_w`
- `status`
- `turbo_boost_enabled`
- `governor`
- `epp`
- `min_freq_mhz`
- `max_freq_mhz`
- `per_core`

`per_core` is currently a list of row maps with:

- `logical_cpu_id`
- `physical_core_index`
- `policy_id`
- `thread_index`
- `thread_count`
- `usage_percent`
- `current_freq_mhz`
- `min_freq_mhz`
- `max_freq_mhz`
- `online`

Compatibility note:

- the daemon still includes `core_id` as a compatibility alias for `logical_cpu_id`

## `GetCpuDiagnostics` Response

`GetCpuDiagnostics` returns a plain string containing:

- CPU capability summary
- CPU write-access summary by control
- readable/writable sysfs paths involved in each control
- suggested shell checks and restart guidance
- current CPU telemetry summary
- logical CPU / thread table

This is intended for diagnostics and copy-to-clipboard workflows rather than as a machine-friendly API.

## `SetLighting`

Arguments:

- `a{sv}` map

Current accepted keys:

- `brightness` -> integer
- `mode` -> string
- `rgb_hex` -> optional string
- `secondary_rgb_hex` -> optional string
- `speed` -> optional string
- `direction` -> optional string
- `zone` -> optional string

Current behavior:

- verified asusd Aura operations are preferred whenever that API exposes the requested control
- when asusd is unavailable, the exact G615JMR target backend routes effect fields through the
  current privileged API v4 `SetAuraEffect` method introduced in v2; active asusd ownership
  suppresses native HID
- brightness falls back to directly writable sysfs, then to `SetKeyboardBacklightBrightness(t)` on `rog-helper-privileged` only for the canonical ASUS WMI LED
- brightness must be an in-range non-negative integer; invalid RGB strings and empty modes return `InvalidArgs`
- unknown keys return `InvalidArgs`; unsupported RGB/effect/speed/zone requests return `NotSupported`
- PolicyKit action `io.github.roghelper.lighting.control` is requested only by `SetLighting`: for
  native Aura effects, or when a direct sysfs brightness write returns a permission error
- reading Lighting refreshes the helper capability/activation probe but never performs PolicyKit
  authorization; `authorization=not_checked` plus `write_path_ready=true` means controls are editable
  and Apply will authorize the operation
- native Aura RGB readiness is independent of the optional sysfs brightness endpoint; a missing
  brightness endpoint does not make a ready native RGB path read-only
- the native target supports single-zone RGB only; zone requests are rejected, ARGB/per-key are
  never inferred, and a successful HID write is reported as accepted without hardware readback

### Verified external asusd Aura contract

ROG Helper enables the DBus backend only for this complete asusd 6.3.8-6.4.0 shape:

- owned service `xyz.ljones.Asusd`
- object returned by the root ObjectManager below `/xyz/ljones/aura/`
- interface `xyz.ljones.Aura`
- required read/write `LedModeData` property with signature `(uu(yyy)(yyy)ss)`
- required read/write `LedMode` property with signature `u`
- required read-only `SupportedBasicModes` and `SupportedBasicZones`, each `au`
- required `AllModeData() -> a{u(uu(yyy)(yyy)ss)}` and `DirectAddressingRaw(aay) -> ()` ABI signatures
- optional read/write `Brightness u` and optional read-only `SupportedBrightness au`

Unknown services, paths, interfaces, signatures, or access modes stay diagnostic-only.
`DirectAddressingRaw(aay)` is required only as a contract fingerprint and is never called; writes
use structured `LedModeData`. The ABI was compared with current upstream ASUS
Linux/asusctl HEAD [`1c456fa3`](https://gitlab.com/asus-linux/asusctl/-/commit/1c456fa3), licensed
MPL-2.0; the local adapter is independently implemented.

## `SetProfile`

Argument:

- string profile name

Current accepted user-facing values:

- `Silent`
- `Balanced`
- `Turbo`
- `Custom`

The daemon normalizes several textual aliases internally.

## `SetGpuMode`

Argument:

- string GPU mode name

The UI uses `gpu_supported_modes` reported by supergfxd rather than inventing modes from laptop
model assumptions. The daemon accepts those known supergfxd names and retains the friendly
`Integrated`, `Hybrid`, and `Dedicated` aliases where the backend allow-list validates the target.

Before a write, the provider reads supergfxd's pending-user-action state. A pending logout, reboot,
or unsafe prerequisite blocks another switch. After a successful request, the daemon reads the
actual mode and transition state again; it does not fabricate a completed mode when readback is
unavailable. Authorization errors belong to supergfxd or its system policy and are never routed to
`rog-helper-privileged`.

## `SetBatteryLimit`

Argument:

- `u64`

Current behavior:

- converted to `u8` by the daemon
- applied through asusd when that backend exposes the feature
- otherwise applied to one exact present `type=Battery` device exposing the documented
  `charge_control_end_threshold` ABI
- direct sysfs is preferred; only write permission denial invokes
  `SetBatteryChargeLimit` with `io.github.roghelper.battery.control`
- actual state is read back; the requested value is never reported optimistically

Range note:

- asusd and the standard fallback share the verified `20..=100` request range
- the UI and persistent preferred-limit configuration deliberately expose the narrower `40..=100` policy range
- this is a product-policy restriction, not a decoding default; out-of-range requests return an error

## CPU Setter Methods

The session daemon always tries the unprivileged provider first. Only `permission_denied` falls
back to the corresponding privileged system method. Unsupported hardware and invalid input do not
cross the privilege boundary. Successful calls are refreshed and checked against telemetry when
readback is available.

### `SetCpuTurbo`

- argument: `bool`

### `SetCpuPowerMode`

- argument: string
- current backend understands quiet/silent, balanced, performance/turbo style modes

### `SetCpuGovernor`

- argument: string

### `SetCpuEpp`

- argument: string

### `SetCpuFreqLimits`

- arguments: `min_mhz`, `max_mhz` as `u64`
- daemon interpretation:
  - `0` -> no value / unset side
  - non-zero -> explicit MHz value

### `SetCpuCoreOnline`

- arguments:
  - `core_id` as `u64` logical CPU / thread id
  - `online` as `bool`

## Errors

The daemon maps its internal `RogError` categories to DBus `fdo::Error` values.

Current mapping:

- dependency missing -> `Failed`
- not supported -> `NotSupported`
- permission denied -> `AccessDenied`
- invalid input -> `InvalidArgs`
- transient failure -> `TimedOut`
- temporarily unavailable -> `Failed`
- unexpected -> `Failed`

The internal presentation taxonomy additionally distinguishes `read-only`, `missing dependency`,
`permission denied`, `transient failure`, and general `unavailable` states. This does not rename
existing DBus errors or status strings.

## Not Currently Exposed

The following features are not part of the current daemon API:

- generic manual fan percentage, RPM-target, or boost writes (method compatibility surfaces exist,
  but unverified hwmon candidates are capability-gated off)
- auto rules setter
- diagnostics bundle export DBus method (a read-only Markdown export is available from
  `rog-helper hardware-report`)

If those are added later, update this file at the same time as `crates/rog-daemon/src/main.rs`.


## Guided first-run setup

GetSetupAssistantSnapshot() → string is an additive read-only session method returning a TOML-encoded SetupSnapshot with bounded system inventory and the typed manual setup plan. Older daemons may lack it; clients show a plan-unavailable message and retain existing status diagnostics. See [Smart Setup](SMART_SETUP.md).
