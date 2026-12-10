# Fan-control backend discovery

Date: 2026-10-06

This report records a read-only investigation on the target ASUS laptop. No sysfs value was written,
no DBus setter was called, no module was changed, and no permission was modified.

## Read-only runtime snapshot (2026-10-06)

The same machine was re-probed with the locally built `rog-helper fans`, `fan-caps`, and
`hardware-report` commands. Host: ASUS ROG Strix G16 `G615JMR_G615JMR`, board `G615JMR`, BIOS
`G615JMR.318`; Linux Mint 22.3, kernel `7.0.0-38-generic`, Cinnamon on X11. `asusd` and
`supergfxd` are not available. The session observed four RPM rows: unlabeled `Fan 1` at 2520 RPM,
CPU at 2500 RPM, GPU at 2800 RPM, and Mid at 3300 RPM. The three ASUS-labeled channels each exposed
eight current curve points with `enable_mode=2`; their raw PWM values and converted percentages are
listed by `rog-helper fans` diagnostics.

The current user session reports `fan_curve_writable=false`, `direct_write_ready=false`, and
`helper_write_ready=false`. The helper is not API-compatible with this source checkout, so this run
did not authorize or attempt a write. Although the privileged package's PolicyKit policy can be
inspected statically, no PolicyKit dialog was opened. Auto restoration, restart recovery, suspend,
resume, and firmware profile transitions were not exercised. These are read-only discovery results,
not a fan write-validation record.

## Target evidence

- Product: `ROG Strix G16 G615JMR_G615JMR`; board `G615JMR`; BIOS `G615JMR.318`.
- Kernel: `7.0.0-28-generic`.
- No `asusd` or `supergfxd` system-bus name or installed system service was found, so there is no
  installed ASUS service interface to introspect for fan control.
- The in-tree `asus_wmi`/`asus_nb_wmi` stack exposes an `asus` hwmon device with three RPM inputs:
  `fan1=cpu_fan`, `fan2=gpu_fan`, and `fan3=mid_fan`. The labels come from the kernel, so RPM mapping
  confidence for those three rows is `hardware_label`.
- A separate `acpi_fan` hwmon device exposes one unlabeled RPM input. It is retained as an independent
  `Fan 1` row; it is not guessed to be a duplicate or assigned to CPU/GPU/Mid. Because this fourth row
  is unlabeled, aggregate mapping confidence remains `unknown`.
- That telemetry device exposes `pwm1_enable`, `pwm2_enable`, and `pwm3_enable`, but no matching
  `pwm1`, `pwm2`, or `pwm3` duty files. The enable files are root-owned and are not treated as a
  complete manual-percent interface.
- A sibling hwmon device named `asus_custom_fan_curve`, backed by the in-tree `asus_wmi` driver,
  exposes three channels. Each channel has eight readable paired
  `pwmN_auto_pointM_temp`/`pwmN_auto_pointM_pwm` attributes plus `pwmN_enable`.
- The curve attributes are mode `0644`, owner `root:root`; the current session daemon user cannot
  write them. No write attempt was made.

Observed read-only curves, preserved as raw ABI values:

| Channel | Temperatures | PWM values |
| --- | --- | --- |
| 1 | 40, 55, 64, 68, 71, 74, 77, 80 | 22, 28, 40, 61, 73, 99, 112, 145 |
| 2 | 40, 55, 64, 68, 71, 74, 77, 80 | 15, 48, 56, 68, 76, 94, 114, 147 |
| 3 | 40, 55, 64, 68, 71, 74, 77, 80 | 7, 7, 61, 86, 91, 102, 112, 122 |

The standard Linux hwmon ABI defines `pwmN` as a 0–255 duty value, `pwmN_enable=1` as manual mode,
and `pwmN_enable=2+` as chip-specific automatic control. It also defines paired automatic curve
attributes, but their exact behavior remains driver-specific. The `asus_wmi` source has separate
CPU, GPU, and Mid fan-curve availability and restore paths. This is credible evidence for a readable
ASUS kernel interface, not sufficient evidence for a safe application write contract.

## Current implementation decision

- `has_fan_reading=true`
- `fan_count=4` (three ASUS-labelled rows plus one separate unlabeled ACPI row)
- `fan_mapping_confidence=unknown` overall; the three ASUS rows individually report `hardware_label`
- `fan_curve_readable=true`
- `fan_curve_writable=true` only when the current environment matches an approved physical-write
  record and the direct or privileged route is ready; the production record table is currently empty
- `has_fan_curves=true` only for safely mapped ASUS WMI channels with the complete eight-point ABI
- manual percentage, RPM target, operational sync control, boost, and custom curve Apply remain false;
  Auto recovery is a separate operation on the structurally mapped channels

Generic `pwmN`, `pwmN_enable`, and `fanN_target` discovery remains diagnostic-only. Manual percent,
RPM-target control, fan sync, and boost are not exposed on this machine because no verified endpoint
implements those semantics.

The structurally recognized ASUS WMI ABI additionally requires the `asus` RPM device and
`asus_custom_fan_curve` device to resolve to the same kernel device, exact CPU/GPU/Mid hardware
labels, eight complete readable point pairs, and enable state 1 or 2. IDs are semantic
(`asus-wmi:cpu`, `asus-wmi:gpu`, `asus-wmi:mid`) and callers never provide a path.

An authorized curve write would validate all eight points, write and read back every temperature and PWM value, and
enable the curve only after the complete payload succeeds. Any partial failure attempts the driver's
factory-default/Auto command. Auto and reset use the narrowly recognized driver command directly. Permission
failures fall back to `rog-helper-privileged` and PolicyKit action
`io.github.roghelper.fans.control`; telemetry does not contact PolicyKit.

Current curve reading is now exposed through `GetFanState` and `GetFanCurves`. It uses the same exact
identity and eight-pair gate, preserves each raw `0..=255` PWM value, reports the converted percentage
and enable mode, and performs no write or authorization request. Its `backend_current` provenance
means only that the values came from current backend readback; it does not claim factory authorship
or ownership. The Cooling page can copy this data into a local draft with **Import Current**. That
operation is distinct from **Restore Auto**, which uses the driver's command `3`; an imported curve
is not labelled as a factory default.

Quiet, Balanced, and Performance are conservative application-provided draft templates, not ASUS
factory modes. Selecting one only updates the local eight-point preview. Apply still uses the shared
validator and no preset is automatically written. Reset Draft returns the local preview to Balanced
without touching hardware.

The helper records active custom control in `/run/rog-helper/fan-control-active`. Marker replacement
is atomic and durably synced, and the marker records the exact semantic channel IDs. While it remains
armed, the helper stays resident instead of taking its normal idle exit. On startup after a crash or
kill, or during clean SIGINT/SIGTERM shutdown, it attempts every recorded channel and clears the
marker only after the complete recorded set returns to Auto. A missing or failed channel leaves the
exact marker set armed for retry. `RuntimeDirectoryPreserve=yes` retains that state across service
restart and stop/start cycles.

Automatic daemon safety restoration tries direct Auto first, then the helper's marker-gated recovery
method. Recovery performs the dedicated `io.github.roghelper.fans.recover` PolicyKit check without
allowing user interaction. The packaged policy permits it only for an active local session, and it
acts only on the helper's root-owned marker. It cannot enable a curve or act without a marker. A hard
failure that prevents both the kernel and the restarted helper from running cannot be recovered
in-process; firmware reboot behavior remains the final safety boundary.

## Safety validation and remaining hardware work

- Shared validation enforces exact point count, temperature and percentage bounds, strictly
  increasing temperatures, and non-decreasing duty. High-temperature and terminal duty floors come
  only from an exact reviewed hardware record; no universal ASUS minimum is assumed.
- Authorized provider writes are serialized. Discovery reads the complete layout before each write; each
  staged value is read back, enable happens last, and any failure invokes Auto reset.
- Before either route, the runtime identity must exactly match an approved model/board/BIOS/kernel/
  driver/channel record. The daemon tries the unprivileged provider first and falls back only on `PermissionDenied`.
  Unsupported or unsafe mappings never invoke the helper.
- The UI distinguishes direct, authorization-required, authorization-denied, helper-missing,
  physical-validation-required, unsafe/read-only, telemetry-only, and unsupported states. Helper
  category readiness does not override physical validation. Curve Apply is enabled only when an
  actionable route exists and the selected local draft is both dirty and valid.
- Cooling provides semantic CPU/GPU/Mid channel tabs when present, eight-point numeric and
  drag/keyboard editing, neighbor clamping, selected-channel import/Auto actions, and no hardware
  writes during local edits. Graph segments are straight visual guides only. CPU/GPU package/system
  temperature markers are labelled as system telemetry rather than fan-mounted sensors; Mid
  temperature is not inferred.
- After SetFanCurve returns, the UI waits for current backend readback to match the request before
  showing confirmed success. A mismatch or absent readback remains visibly unconfirmed. This is UI
  behavior only and does not add a hardware capability or change the physical-validation status.
- Filesystem tests cover complete/incomplete and extra-point layouts, label and canonical-device
  mismatch, trusted IDs, raw-preserving read-only import, point-count rejection, direct success,
  readback conversion, Auto reset, fallback preference, authorization denial, helper unavailability,
  enable-last ordering, injected mid-transaction failure, readback mismatch, and rollback failure.
  Complete recovery-marker startup/idle/shutdown lifecycle coverage remains follow-up test work.
- A read-only runtime re-probe on 2026-10-06 confirmed the target identity, four RPM rows, and
  current eight-point readbacks, but the installed helper API mismatch left every fan write route
  unavailable. This does not validate Apply or Auto on hardware.
- Remaining hardware work is the supervised matrix below, especially real sysfs rollback behavior,
  helper interruption, suspend/resume, and firmware ownership interactions.
- Thermal monitoring is owned by the session daemon while it is running. Temperature samples do not
  expose independent per-sensor ages, fan-stall detection has no target-specific validated threshold,
  and the root helper recovers armed channels on lifecycle events rather than running an independent
  thermal watchdog. The `/run` recovery marker is volatile across reboot; reboot recovery behavior
  is not claimed. These gaps keep custom Apply blocked pending supervised validation and follow-up.

## Hysteresis research outcome

Fan hysteresis is **unsupported**. Mainline Linux at commit `ce1e0223d8ad` exposes no ASUS
hysteresis attribute or device ID, and asusctl/asusd at commit `28b456dec296` has no hysteresis API.
The generic hwmon documentation's optional `*_temp_hyst` vocabulary is not implemented by
`asus-wmi`. Windows G-Helper's proprietary firmware behavior was reviewed only as a UX reference;
its GPL implementation and firmware method were not copied or routed through the helper. Software
hysteresis was also rejected because it would fight firmware with a new active thermal controller.

## Manual hardware validation still required

1. With the current helper stopped, record read-only discovery, CPU/GPU/Mid mapping, all four RPM
   values, and all readable current curves; confirm RPM telemetry and curve import remain available.
2. Install/start a source-compatible helper, then confirm helper readiness without an authorization
   prompt. The currently installed helper is API-incompatible, so this step is presently blocked.
3. Confirm permission-blocked verified channels report `authorization_required` and are not
   advertised as writable until the compatible helper route is ready.
4. Apply one conservative eight-point draft while thermally supervised; do not stress the machine.
5. Record all eight temperature/PWM readbacks, raw and percentage values, and enabled state.
6. Use Restore Auto and confirm firmware/profile-controlled behavior resumes.
7. First complete a successful interactive PolicyKit authorization, then separately cancel and deny
   the prompts; confirm denial/cancellation leave values unchanged and telemetry remains available.
8. Restart the user daemon with a curve active; confirm the helper remains the safety owner.
9. Stop the helper cleanly with a curve active; confirm all-channel Auto and marker removal.
10. Kill and restart the helper with its marker armed; confirm startup recovery and marker removal.
11. Suspend and resume with a supervised curve; confirm ownership and successful Auto restoration.
12. Simulate backend disappearance during a staged transaction; confirm no partial curve is enabled,
    rollback failure is surfaced, and the marker remains armed when full recovery is unproven.
13. Change the firmware/platform profile while a curve is active and confirm the ownership transition
    is safe and accurately reported.

## References

- [Linux hwmon sysfs interface](https://docs.kernel.org/hwmon/sysfs-interface.html)
- [Linux `asus-wmi.c` at reviewed commit `551c722f4080`](https://github.com/torvalds/linux/blob/551c722f40809618230001baccf219193e22fc5a/drivers/platform/x86/asus-wmi.c)
- [Linux `asus-wmi.c` hysteresis audit at `ce1e0223d8ad`](https://github.com/torvalds/linux/blob/ce1e0223d8ad4211275c82a17ed6d43ab81e13d9/drivers/platform/x86/asus-wmi.c)
- [asusctl/asusd fan curves at `28b456dec296`](https://github.com/OpenGamingCollective/asusctl/tree/28b456dec2969e293e0d8eae7a8face629ec4be2/rog-profiles)
- [Windows G-Helper behavioral reference at `54c5bd00da82`](https://github.com/seerge/g-helper/tree/54c5bd00da82e20a0361228e5758f692b3b9560b/app)
- [Original ASUS custom fan-curve driver patch discussion](https://lkml.iu.edu/hypermail/linux/kernel/2109.0/03504.html)

**CUSTOM FAN APPLY IS DISABLED IN PRODUCTION.** The ASUS WMI eight-point transaction is implemented,
but the production physical-write record table is empty. Auto/reset remains a separate, narrowly
scoped recovery operation. Generic PWM, manual percent, RPM target, software curves, sync, and boost
remain unsupported. Hardware testing and maintainer approval are required before adding the first
production record or claiming hardware-validated fan support.
