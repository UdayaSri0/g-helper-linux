# Troubleshooting

For Storage, run `rog-helper storage list`, `rog-helper storage status`, and
`rog-helper storage health`. A missing temperature, usage, or SMART field is
unavailable rather than zero. Compare with trusted host sources as described
in [Storage Management](STORAGE_MANAGEMENT.md); do not grant broad device
permissions to force a reading.

If Storage temporarily reports a disconnected or stale service, its last valid
drive list remains visible until a fresh inventory confirms changes. A value
whose own timestamp has expired is labelled unavailable. Refresh SMART Details
updates the Health & SMART tab using the existing read-only diagnostics API;
opening Storage does not request authentication.

Stage 4A mount/unmount controls are disabled pending atomic target identity
verification. `ExecuteStorageOperation` returns a structured disabled result
without contacting PolicyKit or UDisks2. Use the read-only preview to inspect
current safety evidence; do not run the GUI as root or widen `/dev` permissions.

If an experimental execution path previously left
`~/.local/state/rog-helper/storage-operation.pending`, restarting the daemon
does not clear it when the daemon uses the same home directory. At startup the
daemon treats an existing or unreadable marker as unresolved; it cannot infer
that the backend operation finished safely. First inspect the device and mount
state through trusted read-only host tools, and ensure no UDisks2 operation
remains in flight. Only
then remove that marker manually. Do not delete it merely to make the status
message disappear. A missing or cancelled authorization must make no backend
request; an uncertain readback cannot be treated as success.

This document covers common issues based on the current implementation.

For one consolidated, read-only readiness report, open **Setup & Access** in the UI or run:

```bash
cargo run -p rog-cli -- setup-check
```

The report verifies live APIs where possible and lists binary, systemd, DBus, and sysfs evidence.
It does not elevate privileges or apply any repair automatically.

## Cooling and access diagnostics

Run discovery as the desktop user. Do not run the GUI with `sudo` and do not change sysfs or HID
permissions broadly.

```bash
rog-helper privileged-status
rog-helper sensors
rog-helper fans
rog-helper fan-caps
rog-helper caps
rog-helper lighting-diagnostics
rog-helper thermal-report
rog-helper thermal-report --json
```

The thermal report reads the existing session-daemon snapshot. Sensor identifiers, absolute hardware
paths, GPU UUIDs, and bus IDs are omitted from its output by default. Boottime history timestamps are
elapsed-time coordinates and are not wall-clock event dates.

Interpret fan rows as RPM endpoints. `fresh_numeric` plus `0` means the kernel returned a fresh
numeric zero; `malformed_numeric`, `permission_denied`, `source_removed`, `read_error`, or an expired
timestamp means Unknown/Unavailable. An unlabeled `acpi_fan` row is unverified telemetry and is not
proof of another physical fan. Compare `source`, `stable_id`, and `sampled_at_ms` with a simultaneous
read of `name`, `fan*_label`, `fan*_input`, and the canonical `device` link.

Setup refreshes use non-authorizing helper probes. `authorization_required` means the typed helper
route is ready and PolicyKit will be requested only after Apply. `authorization_denied` is the last
result for that operation; it is not the same as unsupported. Missing `asusd` affects performance
profiles, but a uniquely verified standard battery threshold may still provide charge-limit support.
Missing `supergfxd` affects GPU switching only.

For a consolidated issue attachment, choose **Save redacted report…** on the Diagnostics page, or use:

The Diagnostics export creates a new file and will not replace an existing report; choose another
filename if the destination already exists.

```bash
rog-helper issue-report > issue-report.md
# From the source tree:
cargo run -p rog-cli -- issue-report > issue-report.md
```

This read-only Markdown report is redacted by default. It combines package version, build commit,
inferred installation route, distro/kernel, DMI vendor/model/board/BIOS, relevant services,
capabilities, fan mapping/readback, Aura identity/descriptor, daemon identity, helper readiness,
automation state/timestamp, warning count, and session display/desktop-shortcut status. It omits hostnames,
serials, configuration and profile names, process telemetry, and unrelated session DBus content;
home-directory paths and control characters are redacted. Review the output before sharing.
An inferred installation route is evidence, not authoritative package-manager provenance. The
embedded commit identifies the base revision, may omit local edits, and may be unknown in archives.
Missing backend services remain diagnostic results rather than requiring hardware writes.
Freeform policy results, warning text, and broad Aura DBus discovery content are omitted from the
shareable report. Use local UI diagnostics or the targeted CLI diagnostics for detailed errors.

## Choosing an issue form

Use **Bug report** for a reproducible software problem. Include the exact steps, expected and
actual results, environment details, and a focused redacted diagnostic report when useful.

Use **Feature request** for a user need or proposed behavior. Describe the use case, benefits,
alternatives, and any hardware or platform constraints; priority selection is not required.

Use **Hardware compatibility / validation report** for model-specific discovery, physical tests,
unsupported features, or untested features. Report the evidence level accurately:

- **Read-only discovery** means an endpoint, service, or capability was detected; it does not prove
  that hardware control works.
- **Physical functionality tested** means a safe user-observable function was tested and observed.
- **Verified hardware write with post-write evidence** means a supported write completed and was
  read back or physically observed, with the evidence recorded.
- **Unsupported** means the feature is not supported by the hardware/backend or is deliberately
  unavailable for safety. **Untested** means no conclusion was reached.

Do not perform a potentially dangerous fan, power, GPU, or lighting operation just to complete a
report. For any public attachment, remove API tokens, passwords, usernames, personal information,
hostnames, serial numbers, private filesystem paths, unrelated logs or command output, and other
sensitive hardware or system identifiers. Review `rog-helper issue-report` output before sharing it:
it is read-only and redacted by default, but it is not a substitute for reviewing the final text.

For suspected security vulnerabilities, do not open a public issue. Use the private security
advisory link in the issue chooser. The repository currently has no published `SECURITY.md` policy;
if GitHub's private advisory route is unavailable for your account, contact the maintainer privately
before disclosing sensitive details.

## `Cargo.lock` parse error (`version = 4`)

If you see:

```text
error: failed to parse lock file at: .../Cargo.lock
Caused by:
  lock file version 4 requires `-Znext-lockfile-bump`
```

your Cargo is too old for this workspace lockfile.

Fix by installing or updating Rust through `rustup`:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
rustup toolchain install stable
rustup default stable
cargo --version
rustc --version
```

Then retry:

```bash
cargo build --workspace
```

## Session DBus Issues

The UI talks to `rog-helperd` over the session bus, not the system bus.

Verify that the daemon is visible on the user bus:

```bash
busctl --user list | rg -n "io\\.github\\.roghelper\\.Daemon"
busctl --user introspect io.github.roghelper.Daemon /io/github/roghelper/Daemon
busctl --user call io.github.roghelper.Daemon /io/github/roghelper/Daemon io.github.roghelper.Daemon1 GetTelemetry
```

If these commands fail, start the daemon manually and retry.

## Settings Do Not Persist or `config.toml` Is Invalid

The canonical configuration is:

```text
$XDG_CONFIG_HOME/rog-helper/config.toml
```

When `XDG_CONFIG_HOME` is unset, it is `$HOME/.config/rog-helper/config.toml`. The file is owned by
the current user; do not create it as root. `rog-helperd` is the authoritative writer, so confirm the
session daemon is reachable before changing Settings.

Useful checks:

```bash
systemctl --user status rog-helperd --no-pager
busctl --user call io.github.roghelper.Daemon /io/github/roghelper/Daemon io.github.roghelper.Daemon1 GetConfiguration
```

If TOML is malformed, the application continues with safe defaults and logs a warning; it does not
overwrite the broken file automatically. Correct the syntax or use the confirmed Reset to Defaults
action. A reset replaces only rog-helper's canonical configuration and updates the app-managed
autostart entry to match the default lifecycle state.

An older `$XDG_CONFIG_HOME/rog-helper/ui.toml` is imported only when `config.toml` does not yet
exist. The old file is deliberately retained for recovery. Saved charge-limit, profile, and fan-sync
values are not applied automatically at daemon startup or login.

## Daemon Not Running

Start the daemon first:

```bash
cargo run -p rog-daemon
```

Then start the UI:

```bash
cargo run -p rog-ui
```

If you installed the user service, also check:

```bash
systemctl --user status rog-helperd --no-pager
```

Important note:

- source-tree and portable-prefix service installs resolve `rog-helperd` from `PATH`
- `.deb` installs render an absolute `ExecStart=/usr/bin/rog-helperd`
- packaged desktop installs also ship session DBus activation metadata, so launching the UI can start the daemon even before the user service is enabled

## Privileged Helper or PolicyKit Unavailable

Run the read-only status path through the session daemon:

```bash
cargo run -p rog-cli -- privileged-status
systemctl status rog-helper-privileged.service --no-pager
busctl --system list | rg -n "io\.github\.roghelper\.Privileged|PolicyKit1"
```

Interpretation:

- the first two report sections verify installed files plus the Aura device/alias/descriptor before
  showing the daemon capability status
- `helper installed: no`: the system D-Bus activation file is not installed
- `helper reachable: no`: activation failed, policy blocked the call, or the service exited/faulted
- `helper compatible: no`: the helper API version is not supported by this daemon
- `authorization available: no`: PolicyKit is missing or unavailable
- `authorization state: not_checked`: the non-interactive probe did not authorize silently; no prompt was requested
- `authorization state: denied`: a preceding interactive write was denied
- `privileged categories available: cpu`: the typed CPU fallback is installed and compatible

For a source checkout whose user-session daemon/UI were built with Cargo but whose helper is stale
or absent, install the current root-owned integration only:

```bash
packaging/scripts/install-dev-privileged.sh
```

Never run `rog-helper-ui` or `rog-helperd` with `sudo`.

Inspect service logs with `journalctl -u rog-helper-privileged.service`. The helper is activated on
demand and exits after being idle; an inactive unit by itself is not a fault. Do not run the GTK UI
or `rog-helperd` as root, and do not add local D-Bus rules granting generic root operations.

For cancellation, denial, or a missing PolicyKit agent, retry one meaningful Apply action while an
agent is running and inspect the journal. ROG Helper does not use retained authorization; repeated
writes may prompt again. If a fan write was interrupted, restart the helper and verify the journal
records Auto restoration before attempting another curve.

## Tray Not Visible

The tray uses StatusNotifierItem through `ksni`.

Some desktop environments, especially GNOME, do not show tray icons by default unless an AppIndicator/SNI extension is enabled.

The UI is expected to continue running even if tray support is unavailable.

## Missing `asusd`

Symptoms:

- performance profile controls are disabled
- battery charge-limit controls are disabled
- Dashboard or GPU page explains that `asusd` is required
- Diagnostics or `caps` reports `missing_backend` for profile and charge-limit access when `asusd` is not installed or detected
- Diagnostics or `caps` reports `temporarily_unavailable` for profile and charge-limit access when `asusd` exists but the backend cannot be reached right now

Check:

```bash
cargo run -p rog-cli -- services
cargo run -p rog-cli -- setup-check
cargo run -p rog-cli -- dbus --filter "asus|rog"
cargo run -p rog-cli -- caps
```

Expected current behavior:

- the UI keeps the profile and charge-limit rows visible
- the reason text explicitly mentions `asusd`
- Diagnostics includes either the missing-backend or temporarily-unavailable state in the troubleshooting summary

What to do:

- install and start `asusd`
- restart `rog-helperd`
- recheck `caps` and the Dashboard

## Missing `supergfxd`

Symptoms:

- GPU mode controls are disabled
- the GPU page explains that `supergfxd` is required
- Diagnostics or `caps` reports `missing_backend` for GPU mode access when `supergfxd` is not installed or detected
- Diagnostics or `caps` reports `temporarily_unavailable` for GPU mode access when `supergfxd` exists but the backend cannot be reached right now

Check:

```bash
cargo run -p rog-cli -- services
cargo run -p rog-cli -- setup-check
cargo run -p rog-cli -- dbus --filter "supergfx"
cargo run -p rog-cli -- caps
```

Expected current behavior:

- the GPU page keeps the GPU mode selector visible
- the reason text explicitly mentions `supergfxd`
- Diagnostics includes either the missing-backend or temporarily-unavailable state in the troubleshooting summary

What to do:

- treat archived-upstream `supergfxd` as an optional compatibility backend supported by this implementation, not a universal GPU solution
- check current ASUS Linux/asusctl support for the specific model; this project does not yet use asusd firmware/MUX APIs
- restart `rog-helperd` after changing provider availability, then recheck the GPU page and Diagnostics

## Battery, Profile, or GPU Controls Still Unavailable

If `asusd` or `supergfxd` is present but the control is still unavailable, the current code distinguishes four common cases:

- `unsupported`
  - the backend is reachable, but the current machine does not expose that feature
- `missing_backend`
  - the required system service is not installed or was not detected on the system bus
- `permission_denied`
  - the backend or sysfs path is visible but not writable by the current user
- `temporarily_unavailable`
  - the feature is expected to exist, but the backend or current value could not be confirmed right now

Use:

```bash
cargo run -p rog-cli -- services
cargo run -p rog-cli -- caps
```

Then compare the `*_access_status` and `*_access_reason` fields with what the Dashboard, GPU page, and Diagnostics show.

`cargo run -p rog-cli -- caps` now uses the same backend-failure split as the daemon for `asusd` and `supergfxd`:

- `missing_backend` means the service was not detected
- `temporarily_unavailable` means the service or DBus backend could not be reached right now

## CPU Telemetry Works, But CPU Controls Are Read-Only

CPU telemetry remains available when the daemon cannot write a control. With a compatible helper,
the UI reports `authorization_required` and Apply opens the normal PolicyKit flow. Without it, the
same supported control reports `helper_missing` or `read_only`, not unsupported hardware.

## Fans Visible, But Controls Disabled

This is expected on many laptops. Linux often exposes `fan*_input` RPM telemetry without exposing safe writable control.

Check:

```bash
cargo run -p rog-cli -- fans
cargo run -p rog-cli -- fan-caps
find /sys/class/hwmon -maxdepth 3 -type f \( -name "fan*_input" -o -name "fan*_label" -o -name "pwm*" -o -name "fan*_target" \) -print
```

Expected behavior:

- fan rows remain visible
- the Fans page still shows animated RPM rotors and individual fan cards for telemetry
- curve readback and local editing remain available for a structurally recognized ASUS WMI layout;
  Apply is enabled only for an exact approved physical-write support record
- generic manual percentage and RPM-target controls remain disabled even if candidate files are writable
- Diagnostics lists endpoint paths and permission warnings

## Fan RPM Appears, But Manual Control Is Unavailable

`fan*_input` is normally read-only RPM telemetry. ROG Helper does not treat a matching writable
PWM file as sufficient proof that manual control is safe. A recognized ASUS WMI eight-point ABI and
Auto restore endpoint permit readback and narrow recovery, but custom Apply additionally requires an
exact approved model/board/BIOS/kernel/driver/channel record. No production record currently exists.

Common reasons:

- the kernel driver exposes telemetry only
- the exact ASUS WMI curve device or complete eight-point layout is absent
- the curve files exist but neither the daemon nor the privileged helper can write them
- the ABI is writable but the current environment has no approved physical-write record
- the BIOS, kernel build, driver, board identity, or channel mapping differs from an approved record
- the RPM device labels cannot safely map the curve channel to CPU, GPU, or mid fan
- firmware/BIOS owns the fan policy and ignores software control

The app should degrade to read-only telemetry instead of trying unsafe writes.

## GPU Clock Shows `-- MHz`

The GPU and Cooling pages show NVIDIA utilisation, VRAM, power, and clock values only when the daemon can read them safely. This is best-effort, read-only `nvidia-smi` telemetry refreshed every three seconds.

Common reasons clocks are unavailable:

- `nvidia-smi` is not installed
- the active GPU is AMD or Intel and no clock provider is exposed yet
- the NVIDIA GPU is powered down in hybrid/integrated mode
- the query timed out or the driver reported the clock as unsupported

The UI should show `-- MHz` and continue updating temperature and fan RPM telemetry.

## Permission Denied Writing PWM or Fan Target

If `fan-caps` reports permission warnings, inspect ownership:

```bash
ls -l /sys/class/hwmon/hwmon*/pwm* /sys/class/hwmon/hwmon*/fan*_target 2>/dev/null
```

Do not grant broad sysfs write access. Candidate generic PWM and RPM-target endpoints are not a
supported control backend. The packaged typed helper and its
`io.github.roghelper.fans.control` PolicyKit action do not override the physical-write policy;
administrator authorization is necessary for a privileged write but is never sufficient.

## asusd Present, But Fan Curves Unsupported

Fan curves are hardware and kernel-driver dependent. The current backend requires paired `asus`
RPM telemetry and `asus_custom_fan_curve` hwmon devices that resolve to the same `asus-nb-wmi`
identity. If that exact mapping is absent, `rog-helperd` reports curves unsupported rather than
attempting a generic write.

Useful inspection:

```bash
busctl --system list | grep -Ei "asus|rog|supergfx|power|upower"
cargo run -p rog-cli -- dbus --filter "asus|rog" --service xyz.ljones.Asusd --path / --depth 3
```

## Firmware or BIOS Overrides Curves

Some laptops accept a software fan value briefly and then firmware policy takes over. Use Auto/BIOS mode if fan behavior is inconsistent, and include `fans`, `fan-caps`, and hwmon path output in hardware validation notes.

## Import Current, Reset Draft, and Restore Auto

**Import Current** reads the structurally recognized eight-point curve into the preview. It does not write, enable
a curve, or request PolicyKit. The displayed source is the current firmware/backend data, not a
claim that it is the immutable ASUS factory default. **Reset Draft** only returns the local preview
to the Balanced application preset. **Restore Auto** is the separate hardware action that returns
the narrowly mapped channel(s) to firmware/profile control. Restore Auto does not authorize a custom
curve and a denied Apply must not trigger an unrelated reset.

Quiet, Balanced, and Performance are ordinary ROG Helper drafts and must not be interpreted as ASUS
platform modes. All eight points remain visible before Apply.

## Fan Hysteresis Is Unavailable

The current Linux `asus-wmi` driver and asusctl/asusd expose no verified ASUS hysteresis interface.
ROG Helper therefore shows no enabled hysteresis control, does not call the proprietary Windows
firmware method, and does not run a software loop that competes with firmware.

## Fan Labels Unknown

If `fan*_label` is missing, the app uses `Fan 1`, `Fan 2`, and so on. It does not guess CPU/GPU mapping from position alone.

## Boost Failed or Restored Auto

Boost is currently unsupported because the recognized ASUS WMI curve ABI has no manual-percentage
contract; the compatibility method rejects the request. A future boost backend would have to be
time-limited and restore Auto on telemetry loss or critical temperature.

Typical signs:

- CPU telemetry is visible
- the CPU page keeps the control rows visible
- permission-blocked supported controls remain actionable when the helper is ready
- the CPU banner distinguishes authorization required/denied, helper missing, read-only, and unsupported
- Diagnostics reports `direct_write`, `privileged_write`, and `authorization` per control

Check:

```bash
cargo run -p rog-cli -- caps
busctl --user call io.github.roghelper.Daemon /io/github/roghelper/Daemon io.github.roghelper.Daemon1 GetCpuDiagnostics
ls -l /sys/devices/system/cpu/cpufreq/policy*/scaling_governor
ls -l /sys/devices/system/cpu/cpufreq/policy*/energy_performance_preference
ls -l /sys/devices/system/cpu/cpufreq/policy*/scaling_{min,max}_freq
ls -l /sys/devices/system/cpu/intel_pstate/no_turbo
ls -l /sys/devices/system/cpu/cpu*/online
```

Expected current behavior:

- telemetry remains visible
- Apply uses direct access when available and otherwise requests `io.github.roghelper.cpu.control`
- denial or cancellation shows an error and refreshes the actual value
- Diagnostics lists the real sysfs paths and per-control access source
- there is no fake `Fix permissions` action

What to do:

- inspect helper and PolicyKit status:

```bash
cargo run -p rog-cli -- privileged-status
systemctl status rog-helper-privileged.service --no-pager
```

## CPU Counts Look Wrong On A Hybrid CPU

The current CPU UI distinguishes:

- physical core count
- logical thread count
- per-logical-CPU rows
- cpufreq policy ids

These are not the same number on many hybrid CPUs.

Common example:

- physical cores: `16`
- logical threads: `24`
- cpufreq policies: `24`

Expected current behavior:

- `cpu_count` is shown as physical cores
- `thread_count` is shown as logical threads
- the per-row table lists every logical CPU / thread in deterministic logical CPU order
- policy ids are shown as backend detail, not as the physical core count

If you suspect a mismatch, capture:

```bash
cargo run -p rog-cli -- caps
busctl --user call io.github.roghelper.Daemon /io/github/roghelper/Daemon io.github.roghelper.Daemon1 GetCpuDiagnostics
```

Then compare those values with the CPU page and Diagnostics text.

## Keyboard Backlight Is Visible, But Read-Only

The sysfs lighting fallback controls keyboard backlight brightness only.

Typical signs:

- the Dashboard or Lighting page shows the current brightness
- the brightness control is disabled or writes fail cleanly
- Diagnostics or `caps` shows that the feature is present but not writable

Check:

```bash
cargo run -p rog-cli -- caps
ls -l /sys/class/leds/*/brightness
```

Expected current behavior:

- current brightness can still be shown
- the control stays visible
- the UI does not enable RGB colour unless the daemon reports writable Aura/RGB support

What to do:

- use a native package with `rog-helper-privileged` for the approved ASUS LED fallback, or manage a
  local policy for another unsupported LED endpoint
- restart `rog-helperd` after changing local policy

The packaged helper exposes a typed brightness method for the canonical ASUS LED. The bundled Aura
udev rule is separate: it creates a root-only HID alias and does not grant user access.

## Keyboard RGB / Aura Diagnostics

RGB colour requires either the exact asusd 6.3.8-6.4.0 Aura contract or the exact native
G615JMR target HID identity (including its `G615JM` DMI prefix). An Aura-looking interface or similar ASUS PID is diagnostic evidence,
not enough to enable writes.

Check:

```bash
busctl --system --no-pager list
# If an ASUS lighting service name is actually present:
busctl --system tree SERVICE
busctl --system introspect SERVICE OBJECT_PATH
cargo run -p rog-cli -- lighting-diagnostics
cargo run -p rog-cli -- caps
cargo run -p rog-cli -- dbus --filter "asus|rog|aura|kbd|keyboard|led|rgb"
ls -la /sys/class/leds
ls -l /dev/rog-helper-aura
cat /sys/class/leds/asus::kbd_backlight/brightness
cat /sys/class/leds/asus::kbd_backlight/max_brightness
```

For the exact G615JMR target, first run the supervised sequence as a write-free preflight:

```bash
cargo run -p rog-cli -- lighting-test --safe-sequence
```

It prints the planned effects and `NO HARDWARE WRITE PERFORMED`. Native Aura RGB writes are now
intentionally disabled pending supervised physical validation. The historical confirmation flag
below does not override the gate; native requests are rejected before PolicyKit authorization or HID
access. Do not use it to attempt a hardware write:

```bash
cargo run -p rog-cli -- lighting-test --safe-sequence --confirm-g615jmr-physical-write
```

The command refuses descriptor/interface/driver/DMI mismatch, zero or multiple verified candidates,
active asusd ownership, helper/API mismatch, a missing lighting category or PolicyKit service, and a
missing/mismatched `/dev/rog-helper-aura` alias. Do not bypass a refusal by changing hidraw permissions,
stopping ownership checks, or sending raw reports. `accepted_no_readback` means only that the typed
request returned successfully; record visible behavior separately. If interrupted, verify the final
Static state—the command attempts a neutral Static-white restore but cannot read back physical state.
Copy `lighting-diagnostics` plus the human checklist into an issue; it contains no USB serial or raw
physical sysfs path.

Expected behavior:

- `has_aura: true` only when an exact verified asusd or native Aura/RGB provider is selected
- `has_kbd_backlight: true` can still be true for brightness-only sysfs support
- the Lighting page enables the RGB picker only when `supports_rgb` is true
- helper API v1 is intentionally incompatible with native Aura; current packages require API v4
  (Aura was added in v2, marker-gated fan recovery in v3, and guarded routine Auto semantics in v4)
  and `SetAuraEffect`, plus the root-only `/dev/rog-helper-aura` alias
- `authorization=not_checked` with a ready write path enables local editing; only Apply may prompt
- if asusd is present but no verified contract matches, Diagnostics should keep the interface diagnostic-only
- if asusd owns an ASUS daemon name, native HID is suppressed to prevent competing writes
- native G615JMR success is `accepted_no_readback`; physically inspect the LEDs because HID state
  cannot be read back reliably
- the target is RGB only; ARGB, zones, and per-key controls must remain absent
- if only sysfs is available, Diagnostics should explain that the active backend only supports brightness through `/sys/class/leds/...`
- if write access is blocked, Diagnostics should name the brightness file permission issue
- if a potential Aura-like interface is found but unsupported, include its exact service version, tree, and introspection output in a GitHub issue

If RGB is unavailable, the app should keep brightness controls available when sysfs backlight support exists.
Do not substitute a guessed object path for `OBJECT_PATH`; select it from `busctl tree SERVICE`.
The current target findings are recorded in `AURA_BACKEND_DISCOVERY.md`.

## Missing Telemetry or Limited `hwmon` Coverage

Some systems expose only partial sensor coverage through `hwmon`.

Current implications:

- CPU or GPU temperatures may be missing
- individual fan RPMs may be missing
- NVIDIA dGPU temperature may need to come from `nvidia-smi`

Use:

```bash
cargo run -p rog-cli -- sensors
```

The current telemetry implementation is best-effort:

- `hwmon` is the primary source for temperatures and fans
- `nvidia-smi` optionally supplies NVIDIA utilisation, VRAM, clocks, power, identity, and fallback temperature telemetry
- battery and power state are supplemented by `UPower` and power-supply sysfs

If a metric is not exposed by your system, the UI will show it as unavailable rather than inventing a value.

Thermal history is kept in daemon memory and clears when the session daemon restarts. CPU/GPU
temperatures and verified ASUS CPU/GPU/Mid fan RPM have priority. You can select up to three
additional currently available temperature sensors by their stable IDs in Cooling. A disappeared
selection remains listed as unavailable so it can be removed; it resumes only if the same ID
returns. Zero RPM is the reported value and is not, by itself, evidence of fan failure. Physical
sensor sample age is unknown when the source does not provide it.

Desktop thermal notices are opt-in and informational. They continue while the application is hidden
or running in the background, and stop when the application process exits. They are not an emergency
response channel.

Fan telemetry specifics:

- fan detection is dynamic over the available `fan*_input` files and may report 0, 1, 2, 3, or more fan rows depending on the machine
- hwmon labels are used when available; otherwise the UI falls back to `Fan 1`, `Fan 2`, and so on
- a detected fan row can still show as unavailable if the platform exposes the input but not a usable current RPM value
- the Dashboard, details, and Diagnostics views all use the same detected fan set
- the Diagnostics page lists the detected hwmon device, raw `fan*_input` path, chosen display label, and current RPM state for each fan row

Useful fan checks:

```bash
ls -l /sys/class/hwmon/hwmon*/fan*_input
ls -l /sys/class/hwmon/hwmon*/fan*_label
cargo run -p rog-cli -- sensors
```

## Diagnostics Commands

These commands are useful for most current troubleshooting:

```bash
cargo run -p rog-cli -- services
cargo run -p rog-cli -- dbus --filter "asus|rog|aura|kbd|keyboard|led|rgb|supergfx|power|upower"
cargo run -p rog-cli -- sensors
cargo run -p rog-cli -- caps
cargo run -p rog-cli -- lighting-diagnostics
```

When you are doing real hardware validation instead of one-off troubleshooting, record the outputs in:

- [docs/HARDWARE_SUPPORT.md](HARDWARE_SUPPORT.md)
- [docs/HARDWARE_VALIDATION_TEMPLATE.md](HARDWARE_VALIDATION_TEMPLATE.md)

If documentation and runtime behavior still seem inconsistent, inspect the current source in:

- `crates/rog-daemon/src/main.rs`
- `crates/rog-ui/src/main.rs`
- `crates/rog-providers/src/`


## Guided first-run setup

If setup plans are unavailable, update or restart the session daemon and recheck services. Optional ASUS dependencies on Ubuntu 26.10 use manual guidance. See [Smart Setup](SMART_SETUP.md).
