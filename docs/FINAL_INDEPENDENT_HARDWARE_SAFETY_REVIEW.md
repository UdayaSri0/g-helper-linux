# Final independent hardware safety review

**Review date:** 15 December 2026

**Target:** ASUS ROG Strix G16 G615JMR, BIOS G615JMR.320, Ubuntu kernel
`7.3.0-15-generic` / package `7.3.0-15.15`

**Candidate:** `0.5.0+phase3b.20261211.4`

**Decision:** Keep Gate C deferred. No physical operation is authorized.

The owner’s priority is hardware protection. Gate A and Gate B are passed, but that establishes
package/read-only acceptance only. It does not establish physical fan control safety. The owner has
withheld Gate C approval. No fan operation, custom curve, raw sysfs/EC/ACPI write, marker change,
service reconfiguration, or allowlist change was performed for this review.

## Recommendation

Do not execute the proposed **Cooling → Fan Curve Preview → CPU → Restore Auto / BIOS** operation on
the owner’s primary laptop at this time. All recognized ASUS channels already report Auto. The action
would offer limited evidence about the application route and ordinary telemetry continuity, while
the exact driver path has a broader global-profile side effect and its readback is cached. This does
not justify the remaining physical uncertainty.

Custom fan control remains blocked. Retain firmware-managed cooling and the empty production
custom-write allowlist. Reconsider the Auto experiment only if maintainers identify a concrete
validation need, review the global-profile effect and button semantics, and the owner separately
authorizes that exact operation.

## Evidence levels

- **Source-reviewed:** GUI/daemon/helper routing, PolicyKit action, kernel interface semantics, and
  repository recovery code.
- **Simulation-tested:** Existing mocked sysfs, marker, state-machine, and recovery tests. They verify
  software behavior under fixtures; they do not simulate ASUS firmware.
- **Owner-observed:** Gate A package installation and Gate B read-only runtime/screenshots, including
  current semantic fan mapping and mode-2 readback.
- **Physically demonstrated:** No selected-channel Auto write, custom-curve write, recovery from an
  active curve, fan-failure event, or reboot/suspend recovery has been demonstrated.

No evidence in this review guarantees that hardware will remain safe under every failure.

## Gate C operation scope and kernel finding

The selected GUI CPU action carries the fixed semantic identifier `asus-wmi:cpu`. The application
provider maps it to the recognized ASUS CPU curve channel; the unidentified ACPI RPM endpoint is not
accepted by this route. At the software API layer the request is CPU-selected.

That is not the complete operation scope. The exact Ubuntu source tag for the installed kernel is
`Ubuntu-7.3.0-15.15`, peeled commit
`2085a735aad08911330c94c5ebd21407ba5cf216`, in
`drivers/platform/x86/asus-wmi.c`. The target exposes `throttle_thermal_policy` and reports the
Balanced platform profile. The provider's Auto reset writes state `3` to the selected `pwm1_enable`.
In this driver, state `3` obtains factory-default curve data for that fan and disables its custom
curve state. Because the target exposes the throttle thermal policy interface, the driver then
reapplies its **global current thermal profile** and clears its cached curve-enabled flags for CPU,
GPU, and Mid. The app selects CPU, but this is not guaranteed to be a CPU-only physical effect.

The driver's `fan_curve_enable_show()` reports its in-memory enabled flag. A resulting mode `2` is
not independent firmware readback. The profile WMI call's success also does not prove that firmware
accepted a particular curve state or that a physical fan changed speed. The actual cooling response
and shared-assembly effect remain unknown.

Since the fans already report Auto, the experiment could demonstrate only a limited slice: that an
explicit GUI/API call reaches the helper path when required, PolicyKit responds, the kernel call
returns, the driver's cached mode changes as expected, and observed temperatures/RPM continue to be
reported. It cannot demonstrate recovery from active custom cooling, isolate CPU fan behavior from
the global thermal profile, independently confirm firmware state, or establish thermal protection.

## Risk assessment

| Risk | Rating | Basis and status |
|---|---|---|
| Custom curve operation without exact physical approval | **Critical if enabled; currently blocked** | The production record/allowlist is empty and custom Apply remains disabled. Keep this gate closed. |
| Auto reset’s physical effect on this model | **Unknown** | State 3 invokes factory-default/profile behavior; driver mode readback is cached. No write has been observed physically. |
| Shared cooling impact | **High / Unknown** | The kernel path reapplies global Balanced profile and resets CPU/GPU/Mid curve-enabled cache flags. Shared heatpipes and firmware interactions have not been characterized. |
| Guardian sensor coverage | **High for future custom control** | Current policy does not prove coverage of CPU core maxima, GPU hotspot/junction, VRAM, VRMs, motherboard/chipset, memory, storage, or all shared thermal paths. Exact sensor-to-component mapping and firmware fan floors are not validated. |
| Successful but stale sensor reads | **High / Unknown for future custom control** | The guardian timestamps collection, not the hardware sample. hwmon has no portable sample timestamp; an unchanged successful value may be valid or cached stale data. |
| Guardian unavailability after service failures | **High for future custom control** | Guardian runs in the privileged helper. A blocked kernel operation can block its loop; watchdog restart cannot cancel an in-kernel operation. Repeated starts can hit the systemd limit and leave no live software guardian. |
| Crash recovery across same-boot helper restarts | **Medium, software path only** | Root-owned marker is atomic, semantic-ID scoped, and retained until Auto readback. Retries are bounded per helper run; readback is driver state. |
| Recovery across reboot, power loss, panic, BIOS or OS transition | **Unknown** | Marker lives in `/run` and is volatile. Firmware persistence/default behavior is not established; no persistent journal is used. |
| Wrong channel/path via helper | **Low residual software risk from source review** | Fixed semantic IDs, live rediscovery, ASUS labels/canonical device checks, regular-file and symlink/path validation, scoped PolicyKit action; unknown ACPI endpoint rejected. This is not physical proof. |

## Existing protections and verified software properties

- The GTK application and session daemon are unprivileged. The privileged helper exposes typed,
  narrow D-Bus operations rather than arbitrary paths, shell commands, raw EC commands, or caller
  supplied hardware payloads.
- Fan control calls use the D-Bus sender for PolicyKit authorization with the scoped action
  `io.github.roghelper.fans.control` when the helper route is needed. Authorization is associated
  with the explicit operation. Direct sysfs access, if writable, can avoid the helper prompt; target
  fan controls were observed read-only, so helper authorization is expected here.
- The helper accepts only the semantic IDs `asus-wmi:cpu`, `asus-wmi:gpu`, and `asus-wmi:mid`.
  Discovery checks ASUS fan labels, the canonical ASUS WMI device relationship, endpoint shape,
  channel and point counts, and safe filesystem identity. The extra ACPI RPM endpoint is not a
  write target.
- Custom writes require a future exact hardware record. That record remains absent; generic manual
  percentage, RPM target, synchronization, and boost remain unsupported.
- The fan recovery marker is root-owned runtime state under `/run`, stores only approved semantic
  IDs, uses a private temporary file plus sync/rename, and is not user-writable. Marker corruption
  or unknown IDs fail closed. Recovery is non-interactive and marker-scoped.
- Recovery applies Auto to recorded channels, checks driver readback, and clears the marker only if
  all recorded channels report the expected driver mode. Partial failure retains the marker and
  blocks further custom writes. This proves software-visible driver state only, not firmware or fan
  motion.
- The privileged helper can supervise while the GUI and session daemon are gone. systemd's
  15-second watchdog is notified only after guardian-loop progress; restart delay is five seconds,
  with a limit of five starts per 300 seconds. This is a software service watchdog, not an independent
  thermal controller.
- On suspend preparation, the helper attempts marker-scoped Auto recovery without interactive
  authorization. Resume does not reapply curves. Physical suspend/resume behavior has not been
  validated.

## Unverified assumptions and failure cases

- **Sensors and components:** Current temperature roles and fan IDs do not establish sensing of CPU
  per-core maxima, GPU hotspot, VRAM, VRMs, memory, storage, board zones, or all heatpipe-connected
  loads. Missing component measurements cannot be replaced with assumed temperatures or universal
  thresholds.
- **Fan minima and stall limits:** No verified model-specific PWM floor or minimum RPM evidence is
  available. Test fixture values are not hardware limits. No universal RPM threshold is approved.
- **Freshness:** A successful read may be a driver cache. Repeated identical readings are legitimate
  and cannot by themselves prove either freshness or staleness. Stale-but-successful values are not
  reliably detectable through the present hwmon contract.
- **Blocked operations:** The watchdog can restart a stalled helper, but cannot interrupt a blocked
  kernel/WMI operation already in progress. A restart window and start-limit exhaustion can leave
  software supervision unavailable.
- **Recovery retries:** Retry bounds are per helper run rather than persistent across restarts. The
  marker survives ordinary process/service restarts, but not reboot. Firmware may or may not restore
  cooling automatically across shutdown, warm/cold boot, power loss, kernel panic, BIOS update, or
  dual-boot transitions; these behaviors are unverified.
- **Shared thermal profile:** Reapplying a global performance profile may affect more than one fan or
  other platform behavior. Source proves the driver calls the global profile setter; it does not prove
  the physical outcome on this chassis.
- **Firmware protection:** The application does not disable documented kernel/firmware thermal
  protections. This review cannot certify undocumented firmware behavior or guarantee component
  protection during failure.

## Required work before any future custom-curve proposal

1. Keep the exact-machine custom write allowlist closed until maintainers review actual supervised
   physical evidence.
2. Correct the user-facing Auto operation explanation and decide whether the global-profile side
   effect is acceptable. Do not describe the state-3 request as a CPU-only physical operation.
3. Determine the least side-effecting documented mode for Auto restoration and preserve an explicit
   factory-curve reset operation if that behavior is distinct. Validate the semantics against the
   exact driver contract in mocked tests before proposing hardware use.
4. Obtain exact hardware-specific sensor mapping, sampling-age guarantees or a conservative fail-closed
   alternative, fan RPM floors, and fan-stall thresholds. Do not infer these from fixtures or the
   presence of a readable ABI.
5. Independently review same-boot failure handling, start-limit exhaustion and suspend behavior.
   Establish reboot/firmware behavior under an appropriate controlled procedure before any custom
   curve write is considered.
6. Keep any eventual physical testing supervised and one operation at a time. Prefer a non-production
   validation machine with the same exact board, BIOS, kernel and firmware, or a manufacturer-approved
   procedure. No equivalent spare system or applicable manufacturer test procedure was established
   in this review. Do not substitute experiments on the owner's primary laptop for missing evidence.

## Offline tests reviewed

The following existing fixture-only tests ran on 15 December 2026; **10 passed, 0 failed**:

- `rog-core` thermal safety tests: 5 passed.
- ASUS semantic mapping and read-only curve/reset fixture tests in `rog-providers`: 2 passed.
- Marker partial recovery, driver-mode readback, and exact sensor/RPM policy tests in
  `rog-privileged`: 3 passed.

These exercise simulated providers and temporary fixture data. They do not call the laptop's
hardware interface or establish ASUS firmware behavior. No full workspace suite was run; this
checkpoint changes documentation only.

## Sources

- Exact Ubuntu kernel source, tag `Ubuntu-7.3.0-15.15`, commit
  `2085a735aad08911330c94c5ebd21407ba5cf216`, file
  [`drivers/platform/x86/asus-wmi.c`](https://git.launchpad.net/~ubuntu-kernel/ubuntu/+source/linux/+git/stonking/tree/drivers/platform/x86/asus-wmi.c?h=Ubuntu-7.3.0-15.15).
- Linux v7.3 ASUS WMI source for comparison:
  [`drivers/platform/x86/asus-wmi.c`](https://github.com/torvalds/linux/blob/v7.3/drivers/platform/x86/asus-wmi.c).
- Linux hwmon ABI documentation: [sysfs interface](https://docs.kernel.org/hwmon/sysfs-interface.html).
- ASUS Linux implementation reference: [asusctl fan curves](https://github.com/OpenGamingCollective/asusctl/blob/main/rog-profiles/src/fan_curve_set.rs).
- Windows G-Helper source was compared for behavior only:
  [AsusACPI.cs](https://github.com/seerge/g-helper/blob/main/app/AsusACPI.cs). Windows behavior does
  not establish Linux or this machine's physical safety.

No upstream implementation code was copied. The kernel source remains under its own GPL license;
asusctl is MPL-2.0 and G-Helper is GPL-3.0. Researching their behavior does not authorize code reuse.

## Final decision

**Gate C: Deferred.** The software path is narrowly typed and selected by the CPU semantic ID, but
the exact kernel routes that request through a global current-profile operation on this target, its
readback is cached, and its useful evidence is limited because all fans already report Auto. The
owner withheld approval. No operation was requested or executed. Gate D remains blocked by missing
physical validation, incomplete component/sensor evidence, unknown fan floors, and unverified
recovery lifecycle behavior.
