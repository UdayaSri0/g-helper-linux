# Provider Matrix

Storage uses sysfs and mountinfo for physical inventory, I/O, and volumes;
NVMe hwmon for attributable temperature; cached UDisks2 SMART first, with an
optional bounded smartctl JSON fallback. See [Storage Management](STORAGE_MANAGEMENT.md).

## Selection and access rules

| Domain | Preferred provider | Safe fallback | Access boundary |
| --- | --- | --- | --- |
| Performance profile | verified `asusd` API | none | Missing `asusd` affects profiles only |
| Battery limit | verified `asusd` API | exactly one Battery `charge_control_end_threshold` | Direct write or typed battery-helper Apply with readback |
| GPU mode | optional, archived-upstream `supergfxd` | none | Current switching uses this provider when available; upstream asusd has model-dependent firmware/MUX support, but this repository has not validated or implemented that contract. Do not recommend supergfxd as a universal GPU solution |
| ASUS fan curves | exact ASUS WMI CPU/GPU/Mid ABI mapping plus approved physical-write record | typed fan helper enforcing the same record | Production write records are empty; telemetry and curve import remain read-only |
| Native Aura | verified `asusd` Aura API remains independently writable | allow-listed G615JMR identity/descriptor/alias for discovery and diagnostics; native RGB writes rejected pending supervised physical validation | No arbitrary HID path or packet API; native device detection does not advertise writable RGB capability while validation is absent |

Optional missing providers are setup guidance, not an overall application-health failure. Provider
selection is reported independently from support, mapping verification, helper readiness, and the
authorization result of the last explicit operation.

This document summarizes the current provider modules in `crates/rog-providers/src/`.

For each module, it describes:

- purpose
- whether it reads or writes state
- dependencies
- external service names or file paths
- current risks or limitations

## `asusd`

File: `crates/rog-providers/src/asusd.rs`

- Purpose
  - ASUS platform profile and battery charge-limit integration
- Read / Write
  - Read + Write
- Dependencies
  - system DBus
  - `asusd`-compatible platform interface
- External services and paths
  - current hardcoded endpoint candidates:
    - `xyz.ljones.Asusd` / `/xyz/ljones` / `xyz.ljones.Platform`
    - `org.asuslinux.Daemon` / `/org/asuslinux` / `org.asuslinux.Platform`
- Current limitations
  - only profile and charge-limit coverage are implemented
  - Aura / RGB discovery and verified contract diagnostics are implemented separately; native RGB writes remain disabled pending supervised physical validation
  - fan curve support is modeled in the daemon/API, but this provider does not write ASUS fan curves until an asusd curve interface is discoverable and tested
  - the custom-curve transaction uses the separately recognized ASUS WMI `hwmon` backend, not
    `asusd`, and remains policy-disabled without an approved production record
  - if asusd is present without a fan-curve interface, fan curves are reported as unsupported rather than broken
  - interface compatibility across `asusd` versions is still a live concern

## `aura`

File: `crates/rog-providers/src/aura.rs`

- Purpose
  - ASUS Aura/RGB DBus discovery, exact interface diagnostics, and verified controls
- Read / Write
  - Read + Write when DBus introspection identifies an exact supported property/method contract
- Dependencies
  - system DBus
  - `asusd` service exposing an introspectable Aura/keyboard LED interface
- External services and paths
  - verified service: `xyz.ljones.Asusd`
  - dynamic object path shape: `/xyz/ljones/aura/<device>` from the root ObjectManager
  - interface: `xyz.ljones.Aura`
  - verified ABI: asusd 6.3.8 through 6.4.0, with exact `LedModeData`, `LedMode`,
    `SupportedBasicModes`, `SupportedBasicZones`, `AllModeData`, and `DirectAddressingRaw`
    signatures; brightness properties are optional and raw addressing is never called
- Current limitations
  - object paths are learned from the ObjectManager rather than guessed
  - Aura-looking method/property names do not enable controls by themselves; signatures must match
  - if Aura is absent or unverified, the daemon keeps the safe keyboard brightness fallback and
    reports RGB/modes unsupported
  - unknown asusd versions/contracts remain diagnostic-only
  - exact target evidence and the implementation gate are in `AURA_BACKEND_DISCOVERY.md`

## `aura_hid`

File: `crates/rog-providers/src/aura_hid.rs`

- Purpose
  - privacy-conscious ASUS hidraw discovery, exact target matching, and deterministic effect encoding
- Read / Write
  - provider discovery is read-only; the privileged helper owns the only transport write
- Verified target
  - DMI board prefix `G615JM` (target record `G615JMR_G615JMR`)
  - USB `0b05:19b6`, interface `00`, kernel driver `asus`
  - report descriptor SHA-256 `bdcf63294f0793588d96a966c08b1e28062b36b5fdf5d54e714b0102bf1e1094`
  - output report `0x5d`, 63-byte descriptor payload / 64-byte write
  - protocol family `asus-g615jm-laptop-aura-64`
- Current limitations
  - single-target RGB only: no ARGB, zones, or per-key control
  - modes are Static, Breathe, Rainbow Cycle, Rainbow Wave, and Pulse
  - no reliable effect-state readback; success means the fixed three-report write was accepted
  - no other ASUS PID, interface, descriptor, or model is writable
  - the exact `asus` HID driver is part of the matcher, not merely a diagnostic field; the helper
    revalidates it again on the opened file descriptor
  - ROG Helper's own `io.github.roghelper.Privileged` service is excluded from asusd/Aura service
    candidate discovery

## `supergfx`

File: `crates/rog-providers/src/supergfx.rs`

- Purpose
  - GPU mode discovery and switching
- Read / Write
  - Read + Write
- Dependencies
  - system DBus
  - `supergfxd`
- External services and paths
  - `org.supergfxctl.Daemon`
  - `/org/supergfxctl/Gfx`
  - `org.supergfxctl.Daemon`
- Current limitations
  - current safety model is based on supported modes and pending-action hints
  - there is no richer runtime “dGPU busy” heuristic yet
  - some backend-specific modes are collapsed into a simpler app model

## `upower`

File: `crates/rog-providers/src/upower.rs`

- Purpose
  - battery and power-source telemetry from standard Linux power services
- Read / Write
  - Read
- Dependencies
  - system DBus
  - `UPower`
- External services and paths
  - `org.freedesktop.UPower`
  - `/org/freedesktop/UPower`
  - `org.freedesktop.UPower.Device` objects
- Battery design/full-charge energy properties are reported in Wh when both values are available.
- Current limitations
  - battery and line-power state are best-effort
  - telemetry depends on what the host `UPower` implementation exposes
  - capacity values remain unavailable when the host does not report a valid design/full-charge pair

## `hwmon`

File: `crates/rog-providers/src/hwmon.rs`

- Purpose
  - temperature and fan-RPM telemetry from Linux hwmon sysfs
- Read / Write
  - Read + policy-gated ASUS WMI fan transactions; no production machine is currently authorized
- Dependencies
  - `/sys/class/hwmon`
- External services and paths
  - `/sys/class/hwmon`
  - `temp*_input`
  - `fan*_input`
  - `fan*_label`
  - `fan*_min`
  - `fan*_max`
  - `fan*_target`
  - `pwm*`
  - `pwm*_enable`
  - `pwm*_mode`
  - `pwm*_auto_point*`
  - optional label files
- Current limitations
  - fan mapping confidence is explicit: raw `fan*_label` values are hardware-labelled; generated display names remain unknown rather than authoritative mappings
  - CPU/GPU identification depends on hwmon names and labels
  - some hardware exposes only partial data
  - fan discovery is dynamic over `fan*_input` files and may yield zero, one, or many rows depending on the platform
  - raw `fan*_label` files are optional; when missing, the daemon/UI fall back to `Fan 1`, `Fan 2`, and so on
  - a detected fan input may still have no current RPM value, which is surfaced as unavailable rather than dropped from diagnostics
  - `pwmN`, `pwmN_enable`, and `fanN_target` are diagnostic candidates only; existence or writable file permissions do not establish safe hardware semantics
  - ASUS WMI candidates are diagnosed read-only, but control and current-curve import require the
    exact eight-pair layout, expected enable mode, canonical-device relationship, and labelled mapping
  - verified current curves preserve raw PWM values and expose consistently rounded percentages;
    reading never uses the privileged helper
  - a complete readable ASUS WMI curve ABI can enable readback and Import Current, but cannot by
    itself enable direct or typed privileged custom writes
  - generic hwmon fan writes remain withheld; only the exact ASUS WMI curve layout, ranges,
    fan/channel mapping, permissions, and firmware Auto restore contract may enable control
  - permission-denied and candidate paths remain diagnostics, not fatal startup errors
  - custom Apply requires an exact approved model/board/BIOS/kernel/driver/channel support record;
    current priority is authorized direct write, the typed helper for permission denial, read-only
    telemetry/curve discovery, then unsupported diagnostics
  - no verified ASUS hysteresis backend exists; application presets are UI drafts, and saved curves
    remain outside this provider

## `cpu`

File: `crates/rog-providers/src/cpu.rs`

- Purpose
  - generic Linux CPU telemetry and control
- Read / Write
  - Read + Write
- Dependencies
  - sysfs
  - procfs
  - Intel RAPL when available
- External services and paths
  - `/sys/devices/system/cpu`
  - `/sys/devices/system/cpu/cpufreq`
  - `/proc/stat`
  - `/sys/class/powercap`
  - Intel `no_turbo` and generic `cpufreq/boost` control files
- Current limitations
  - generic Linux backend, not ASUS-specific
  - write support depends on sysfs permissions
  - probes and reports per-control readable/writable sysfs paths instead of exposing only a coarse write boolean
  - direct writes are preferred; supported permission-blocked operations use typed helper methods
    authorized by `io.github.roghelper.cpu.control`
  - root writes require exact numeric CPU/policy directory shapes, approved attribute leaves,
    regular final files, canonical containment, detected choice/bounds validation, and readback
  - power-mode application may intentionally use only governor or only EPP when that is all the platform exposes
  - current code still needs maintenance cleanup

## `kbd_backlight`

File: `crates/rog-providers/src/kbd_backlight.rs`

- Purpose
  - keyboard backlight brightness probing and sysfs write support
- Read / Write
  - Read + Write
- Dependencies
  - LED sysfs entries
- External services and paths
  - `/sys/class/leds`
  - preferred LED name: `asus::kbd_backlight`
  - `brightness`
  - `max_brightness`
- Current limitations
  - brightness only
  - no RGB colour support
  - direct write access depends on permissions; privileged fallback is approved only for the
    canonical ASUS WMI keyboard LED and never accepts a caller path
  - the privileged route revalidates the canonical ASUS WMI identity, fixed maximum, regular
    brightness attributes, and parent containment immediately before write

## `lighting`

File: `crates/rog-providers/src/lighting.rs`

- Purpose
  - combine sysfs keyboard backlight and asusd Aura probe data into a copyable lighting diagnostics report
- Read / Write
  - Read only diagnostics helper
- Dependencies
  - `kbd_backlight`
  - `aura`
  - native `aura_hid` scan results supplied by the daemon
  - `rog-core` lighting diagnostics model
- Current limitations
  - it reports backend capability and probe evidence; it does not perform hardware writes itself
  - report quality depends on what DBus introspection and sysfs permissions expose on the host

## `nvidia_smi`

File: `crates/rog-providers/src/nvidia_smi.rs`

- Purpose
  - optional read-only NVIDIA temperature, utilisation, VRAM, clock, power, and identity telemetry
- Read / Write
  - Read only
- Dependencies
  - `nvidia-smi` binary
- External services and paths
  - one multi-field `nvidia-smi --query-gpu=... --format=csv,noheader,nounits` invocation per refresh
- Current limitations
  - hwmon remains authoritative for the shared GPU temperature field
  - the daemon refreshes this provider every three seconds and caches values between ticks
  - multiple GPUs are parsed and the lowest NVIDIA index is selected deterministically
  - individual `N/A` or malformed metrics remain absent
  - depends on `PATH`
  - command absence, driver unload, failure, or timeout is handled as optional unavailability

## `power_supply`

File: `crates/rog-providers/src/power_supply.rs`

- Purpose
  - supplement battery telemetry and provide a standard charge-limit fallback when asusd cannot
    provide that control
- Read / Write
  - Read + Write for one safely identified standard `charge_control_end_threshold`
- Dependencies
  - `/sys/class/power_supply`
- External services and paths
  - battery directories under `/sys/class/power_supply`
  - fields such as `status`, `cycle_count`, `energy_full`, `energy_full_design`, `charge_full`, `charge_full_design`, `power_now`, `current_now`, and `voltage_now`
  - optional `charge_control_end_threshold` documented by the Linux power-supply ABI
- Current limitations
  - telemetry chooses a deterministic present `type=Battery` device
  - depends on platform field naming and presence
  - matching `energy_full_design` / `energy_full` values are converted from micro-Wh to Wh; matching `charge_full_design` / `charge_full` values are converted from micro-Ah to mAh; energy and charge values are never combined
  - capacity remains unavailable when either value in the selected pair is missing, malformed, or non-positive
  - charge-limit writes require exactly one present battery exposing the standard attribute;
    ambiguous multiple targets are rejected
  - caller input is a percentage only, validated to 20..=100; the endpoint is internal and actual
    post-write state is returned because drivers may round the value
  - asusd is always preferred when it exposes the feature
  - permission denial can use only `io.github.roghelper.battery.control`; unsupported hardware does
    not request authorization

## `memory`

File: `crates/rog-providers/src/memory.rs`

- Purpose
  - RAM, swap, PSI, zram, zswap, and top-process telemetry
- Read / Write
  - Read only
- Dependencies
  - procfs
  - selected sysfs files
- External services and paths
  - `/proc/meminfo`
  - `/proc/vmstat`
  - `/proc/pressure/memory`
  - `/proc/swaps`
  - `/proc/<pid>/status`
  - `/etc/passwd`
  - `/sys/module/zswap/parameters/enabled`
- Current limitations
  - best-effort process scanning
  - some fields depend on kernel support
  - top-process output mixes telemetry with presentation-oriented formatting

## `dbus`

File: `crates/rog-providers/src/dbus.rs`

- Purpose
  - generic system-bus discovery and introspection helpers
- Read / Write
  - Read only
- Dependencies
  - system DBus
- External services and paths
  - arbitrary system DBus names and object paths
  - `org.freedesktop.DBus.Introspectable`
- Current limitations
  - intended for diagnostics and probing
  - current introspection parsing is lightweight and regex-based

## `setup`

File: `crates/rog-providers/src/setup.rs`

- Purpose
  - aggregate bounded, unprivileged readiness checks for Setup & Access and the CLI
- Read / Write
  - Read only
- Dependencies
  - existing asusd, supergfxd, UPower, NVIDIA, CPU, keyboard-lighting, and fan probes
  - session/system DBus, `systemctl show`, PATH lookup, and sysfs metadata
- Current behavior
  - live expected API calls determine readiness
  - executable and systemd-unit discovery is retained only as diagnostic evidence
  - NVIDIA relevance is based on detected PCI display hardware
  - no command is executed for remediation and no permission is changed
- Current limitations
  - service checks use bounded timeouts and report unreachable when an API stalls
  - package installation guidance remains documentation-based because package names and commands vary by distribution

## `traits`

File: `crates/rog-providers/src/traits.rs`

- Purpose
  - define the intended provider abstraction surface
- Read / Write
  - Not a runtime backend
- Dependencies
  - `rog-core` domain types
- External services and paths
  - none directly
- Current limitations
  - trait surface is broader than current backend coverage
  - the traits remain broader than current backend coverage; `FanProvider` has a runtime
    implementation for the narrow ASUS WMI curve/Auto subset, not for generic duty or RPM targets

## `display`

File: `crates/rog-providers/src/display.rs`

- Session-bound X11 RandR discovery and manual refresh selection, invoked by the unprivileged UI
  in its active desktop environment.
- Discovers exactly one connected internal panel and advertises only rates for its active mode.
- Revalidates before Apply, uses fixed executable/arguments without a shell, reads back the active
  rate, and attempts previous-rate rollback on failure.
- Wayland, external-only targets, and AC/Battery display automation remain unsupported.
- Unit-tested backend contract; physical refresh changes have not been validated in this stage.

See [DISPLAY_POWER_DISCOVERY.md](DISPLAY_POWER_DISCOVERY.md) for research and limitations.

## Summary

The provider layer already covers a meaningful amount of real system integration, but it is still uneven:

- profile, battery limit, GPU mode, sysfs keyboard brightness, CPU control, and multiple telemetry sources are implemented
- Compatible asusd Aura RGB remains writable under the exact 6.3.8-6.4.0 contract. Native G615JMR
  Aura remains discoverable for diagnostics, but native RGB writes are disabled pending supervised
  physical validation; #63 remains open.
- ASUS WMI eight-point fan curves and Auto restore are implemented behind exact identity/layout
  checks; generic fan duty and RPM-target writes remain unsupported
- the broader provider traits and a unified telemetry abstraction are not implemented end-to-end

When updating provider-related docs, compare against:

- `crates/rog-providers/src/lib.rs`
- `crates/rog-providers/src/traits.rs`
- `crates/rog-daemon/src/main.rs`


## Guided first-run setup

Guided setup reuses service probes and reports distro/kernel/driver identity and observed manager processes. asusd writes require matching runtime XML signatures. See [Smart Setup](SMART_SETUP.md).
