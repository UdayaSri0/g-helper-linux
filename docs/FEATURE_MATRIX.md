# Feature Matrix

Storage Management is read-only: dynamic physical inventory, block I/O,
mounted-volume usage, attributed NVMe temperature, and optional cached SMART.
Coverage varies by hardware and access. See [Storage Management](STORAGE_MANAGEMENT.md).
The current page has a persistent responsive master-detail UI with in-place
telemetry updates; interactive hardware acceptance remains a separate release gate.

This matrix reflects the current implementation in the repository today. It is based on the code in `crates/rog-core`, `crates/rog-providers`, `crates/rog-daemon`, `crates/rog-privileged`, `crates/rog-ui`, and `crates/rog-cli`.

| Feature | Backend / provider | Read / Write | Current status | Notes / limitations |
| --- | --- | --- | --- | --- |
| Session daemon API | `rog-daemon` | Read + Write | Implemented | Session bus API exposed at `io.github.roghelper.Daemon` |
| Privileged control helper | `rog-privileged` + PolicyKit | Write | Implemented, security-reviewed | API v4 enforces guarded routine Auto requests and root-marker-gated Auto-only emergency recovery; v2 added high-level native Aura effects. No method accepts paths, commands, programs, environments, or raw hardware payloads |
| Privileged helper diagnostics | `rog-daemon` + `rog-cli privileged-status` | Read | Implemented | Distinguishes missing, unreachable, incompatible, PolicyKit unavailable, authorization denied, and backend/category unsupported states; the CLI also verifies installed systemd/D-Bus/PolicyKit/udev files, Aura alias, descriptor, and protocol without hardware writes |
| Diagnostics CLI | `rog-cli` + provider layer | Read | Implemented | Includes consolidated `setup-check` plus service, DBus, sensor, capability, fan, and keyboard lighting/RGB inspection |
| Application keyboard shortcuts | GTK main window | Local UI actions | Implemented | `Ctrl+1` through `Ctrl+9` and `Ctrl+,` open pages. `Ctrl+W` uses the window close preference, `Ctrl+Q` quits, and `F1` opens keyboard shortcut help |
| Desktop hotkey commands | `rog-cli` -> session daemon | Manual shortcut binding | Implemented, desktop-owned | Profile cycle, keyboard brightness up/down/toggle, and automation pause/resume; no key capture, global registration, GPU switch, or page activation |
| Setup & Access readiness | `setup` provider + daemon DBus + GTK UI | Read | Implemented | Core installation health is independent of optional providers; Apply-time authentication and fan telemetry-only states are capabilities, not setup issues |
| Capability probing | `rog-daemon` startup + providers | Read | Implemented, partial | Fan capability keys now include reading, manual percent, RPM target, curves, sync, boost, count, and backend; writable support is still hardware/backend-dependent |
| Performance profile | `asusd` | Read + Write | Implemented | Requires `asusd`; UI exposes quick actions and GPU-page controls |
| Battery charge limit | `asusd`, then standard `power_supply` ABI | Read + Write | Implemented | asusd remains preferred; fallback requires one exact `type=Battery` device with `charge_control_end_threshold`, validates 20..=100, and uses direct write before the typed PolicyKit helper |
| GPU mode | optional `supergfxd` | Read + Write | Backend-dependent | Requests are delegated to compatible `supergfxd`; upstream asusd documents model-dependent firmware/MUX support, but this project has no validated asusd MUX implementation and writes no GPU mode directly to hardware |
| Keyboard backlight brightness | verified asusd API, then sysfs LED, then typed helper | Read + Write | Implemented | Direct routes are preferred; privileged fallback is limited to the canonical approved ASUS keyboard LED |
| Lighting mode | verified asusd Aura, native-target diagnostics, or independent keyboard-brightness fallback | Read; backend-dependent Write | Native RGB safely disabled | Compatible asusd RGB remains independently supported; native G615JMR discovery/diagnostics remain available but native RGB writes are rejected pending supervised physical validation; sysfs brightness is a separate control. |
| Aura / RGB lighting | exact asusd 6.3.8-6.4.0 DBus contract or native G615JMR target HID | asusd: Read + Write; native: Read-only diagnostics | Native RGB writes intentionally disabled pending supervised physical validation | Native device/protocol discovery and diagnostics remain; the supported encoder is retained, but no native HID RGB write is available until reviewed physical validation. Compatible asusd RGB is unchanged. ARGB, zones, and per-key RGB are not claimed. |
| Aura preflight CLI | `lighting-test --safe-sequence` | Read-only | Implemented; native writes gated off | Preflight remains available. The legacy native confirmation option cannot override the production safety gate; physical validation remains NOT RUN and tracked by #63. |
| Lighting control centre | GTK4/libadwaita + daemon lighting map | Local staging + capability-gated Apply | Implemented | Native RGB Apply is unavailable while physical validation is absent; the page retains diagnostics and previews, compatible asusd RGB where supported, and independently supported keyboard brightness. A preview is not confirmation of a physical effect. |
| Fan RPM telemetry | `hwmon` | Read | Implemented | Best-effort dynamic 0..N detection; Cooling shows bounded mapped-only RPM animation, circular temperature gauges, individual cards, and collapsed diagnostics while keeping read-only fans visible |
| Advanced thermal sensors and history | `thermal_sensors` + daemon memory | Read | Partial | Read-only hwmon/ACPI inventory with limited-confidence hashed device identity, bounded history, CPU/GPU priority, and visible gaps; broader component mapping, fan history, and physical validation remain incomplete |
| Advisory thermal diagnostics | Session daemon | Read | Partial | Reports sensor/RPM availability changes, resume gaps, and observed temperature rises; no thermal safety thresholds, throttle inference, or hardware changes |
| Thermal report | `rog-helper thermal-report` | Read | Implemented, partial | Uses daemon-collected snapshot; supports `--json`, omits raw sensor IDs and hardware paths by default; no notification preferences or alerts |
| Fan manual percent control | generic hwmon candidates only | Write | Unsupported | Generic PWM candidates remain diagnostic-only; writable file permissions alone never authorize a write |
| Fan RPM target | generic `hwmon` candidates only | Write | Unsupported | `fanN_target` candidates remain diagnostic-only until a separately reviewed backend contract exists |
| Fan curves | recognized ASUS WMI hwmon ABI + physical-write policy | Read + gated Write | Read implemented; production Apply disabled | `has_fan_curves` indicates recognized interface/readback presence; `fan_curve_writable` is separate. Apply additionally requires an exact approved model/board/BIOS/kernel/driver/channel record; the production record table is empty. Writability and helper authorization alone never grant Apply |
| Current backend curve import | recognized ASUS WMI + daemon/UI | Read + local draft | Implemented; physically unvalidated | Import is unprivileged and non-mutating, preserves raw ABI values, labels the readback origin `backend_current`, and remains distinct from Restore Auto; it never activates the imported curve or claims it was factory-authored |
| Conservative fan presets | GTK Cooling page | Local draft | Implemented | Quiet, Balanced, and Performance are application drafts, not ASUS modes; all eight points are shown and nothing is written until Apply passes the shared validator |
| Fan hysteresis | no verified Linux ASUS ABI | None | Unsupported | Mainline Linux and current asusctl/asusd expose no verified ASUS hysteresis interface; no Windows firmware method or software control loop is used |
| Sync fan control | daemon/UI compatibility state only | None on current backend | Unsupported on verified curve backend | The setting/API remain for compatibility, but capability is false because synchronized curve application and generic manual percent are unsupported |
| Boost mode | no verified backend | Write | Unsupported | Generic manual-duty writes are deliberately disabled, so boost is not advertised |
| CPU telemetry | `cpu` + `hwmon` + RAPL when available | Read | Implemented | Includes usage, temperature, clocks, package power in watts when available, cached 60-sample usage history/sparkline, physical-core/logical-thread counts, and per-logical-CPU state |
| CPU controls | `cpu` sysfs backend + privileged fallback | Read + Write | Implemented | Direct writes are preferred; only permission-blocked supported controls fall back to the helper, with validation and readback |
| Battery and power telemetry | `UPower` + `power_supply` | Read | Implemented | Best-effort combined view; design and full-charge capacity are shown only when a valid matching energy (Wh) or charge (mAh) pair is available; sysfs fills gaps `UPower` may not expose |
| Memory and swap telemetry | `memory` provider | Read | Implemented | Includes RAM, swap, PSI, zram, zswap, and top processes |
| NVIDIA GPU telemetry | `nvidia-smi` | Read | Implemented | One daemon-side query every three seconds provides optional utilisation, VRAM, clocks, power, identity, and temperature; cached utilisation/temperature histories use real samples, hwmon temperature stays preferred, and fields degrade independently |
| Diagnostics page | `rog-ui` + daemon capability/warning data | Read | Implemented | Includes structured per-control `control_privilege_matrix`, fan mapping, CPU access, battery backend/access, GPU external-service state, and lighting diagnostics |
| About page | `rog-ui` | Read | Implemented | Leads with packaged identity/icon and version, uses Cargo metadata with fallbacks, and shows maintainer info, source/support links, and release-status text |
| Manual update check | `rog-ui` + GitHub Releases API | Read | Implemented | Manual only; executable replacement is disabled until a signed release manifest can be verified with a pinned public key; manual release-page downloads remain available |
| Tray menu | `rog-ui` + `ksni` | Read + Write | Implemented | Depends on desktop support for StatusNotifierItem / AppIndicator |
| Settings page | `rog-ui` + daemon configuration API | Read + Write | Implemented | Includes named preset management, AC/Battery automation, and a private new-file-only TOML backup of persisted settings; unknown future fields are preserved with a sensitive-data warning; export never applies settings |
| Persistent configuration | `rog-core` + `rog-daemon` | Read + Write | Implemented | Version 3 XDG `config.toml`, legacy `ui.toml` migration, field-level fallback, unknown/future-field preservation, validation, and atomic replacement |
| UI lifecycle preferences | `rog-ui` + daemon config/XDG autostart | Read + Write | Implemented | Close behavior, launch-on-login, start-minimized-to-tray, and the close-to-tray hint now live on Settings |
| Remembered hardware/control preferences | `rog-daemon` config | Read + Write | Implemented, inert | Preferred charge limit, last manual profile, and fan-sync preference are saved but never applied at boot/login |
| Auto mode / policy automation | `rog-core` state machine + `rog-daemon` | Read + Write | Policy selection implemented; writes blocked | Fresh physical-source gating, 5-second source/threshold dwell, optional battery hysteresis with an explicitly selected recovery preset (no AC fallback), persistent manual override, and explicit Resume; hardware application stays disabled pending transition and resume verification |
| Persistent fan curves | Named profile config | Save only | Implemented, inert | Semantic CPU/GPU/Mid targets, exactly eight safety-validated points, provenance, and per-curve schema version; saved curves do not prove current hardware support |
| Automation rules | Named presets + daemon policy runtime | Read + Write | Safety-gated implementation | Per-operation revalidation, readback-confirmed component results, generation cancellation, and three-attempt backoff are implemented; hardware writes remain disabled pending physical transition and resume validation |
| Named hardware profiles / presets | `rog-core` config model + daemon profile CRUD + Settings | Save only | Implemented, inert | Named presets persist semantic desired settings and stable IDs; saving, duplicating, renaming, and deleting never applies hardware; curves/effects remain subject to live capability and safety checks |
| Display refresh control | shared `rog-providers::display` X11 RandR session backend | Read + Write | Implemented, session-limited | UI invokes the provider in its active session; manual only; internal panel, current mode, and rates are discovered live; same-mode advertised rates only; best-effort previous-rate rollback; Wayland and AC/Battery automation unsupported |
| Global hotkeys | None | Write | Missing | Global bindings are managed by the desktop |
| Keyboard timeout | None | Read + Write | Missing | ASUS WMI brightness sysfs exposes no timeout; software idle behavior is omitted to avoid conflicting with desktop power management |

## Notes

- The provider and domain layers already contain abstractions for fan curves, lighting, and automation beyond what the current runtime exposes.
- The current feature surface is broader than some older milestone-era docs suggest.
- When documentation and source disagree, inspect:
  - `crates/rog-daemon/src/main.rs`
  - `crates/rog-ui/src/main.rs`
  - `crates/rog-providers/src/`
