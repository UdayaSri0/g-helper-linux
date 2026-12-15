# Phase 4 hardware safety hardening

**Scope:** software and fixture-only validation. No host hardware operation, package
installation, recovery-marker change, service reconfiguration, or production allowlist change.

## ASUS Auto operation policy

Routine Auto requests and marker-scoped emergency recovery are distinct operations. A routine
`SetFanAuto` or `ResetFansToAuto` request dispatches to the existing non-interactive recovery
path when the root-owned marker is armed; without a marker it can only no-op on complete driver
Auto readback, or fails closed:

- A routine selected-channel or all-channel Auto request succeeds without a write only when
  exactly one verified CPU, GPU, and Mid channel is present and each driver readback reports
  mode 2. This is recorded as a software no-op. It does not establish live firmware state.
- If any recognized channel is absent, duplicated, unmapped, unreadable, or reports a mode other
  than 2, the routine request fails closed. The current kernel reset command may reapply the
  global thermal profile, so the UI, daemon, provider, and privileged API do not issue it as an
  ordinary user request.
- When the root-owned recovery marker exists, the privileged helper bypasses the routine no-op
  predicate and restores the recorded semantic channel IDs through the existing non-interactive
  recovery path. It verifies driver readback and retains the marker on failure. A cached Auto
  mode cannot suppress this recovery.
- The daemon no longer attempts a direct sysfs Auto write before its helper fallback, nor does it
  use its in-memory curve ownership flag to treat an absent recovery marker as successful recovery.
  Every routine request passes through the helper policy. The CLI reports interface detection,
  driver-reported mode, routine request eligibility, and emergency recovery separately.

The exact operation scope remains kernel-dependent. On the reviewed Ubuntu 7.3.0-15.15 source,
mode 3 on this target enters the throttle thermal-policy path and reapplies the global profile.
Readback mode 2 is an in-driver cached state. The UI therefore uses “driver-reported Auto” and
“firmware state unverified” language; it does not present the request as CPU-only physical
control.

## Mixed-version compatibility

The privileged API epoch is now 4 because API v3 helpers can execute the legacy global reset for
routine `SetFanAuto`/`ResetFansToAuto` requests. A Phase 4 daemon rejects a v3 helper. The session
API epoch is now 2 so current UI clients reject an old daemon left running after package upgrade;
new daemons likewise mark a v1-era UI/session contract stale. The v4 helper retains its own guard
because older daemons can remain alive temporarily and still call the existing D-Bus methods.

Compatibility boundaries:

- Old UI with new daemon: the UI sees session API mismatch and treats the daemon as stale; current
  daemon method guards remain authoritative if a request is nevertheless sent.
- New UI with old daemon: the UI sees session API mismatch and disables stale-service controls.
- New daemon with old helper: API v3 fails exact helper compatibility; privileged fallback is not
  eligible.
- Old daemon with new helper: the helper applies its v4 Auto guard even if an older caller invokes
  the existing method. Old daemons may first attempt direct unprivileged sysfs access; this works
  only if local permissions explicitly grant it. The package does not grant those permissions.
- Old UI and old daemon processes that both remain running after an upgrade continue executing their
  old code until restarted. Close/restart the application and session daemon after upgrade before
  relying on the new policy. Package scripts restart an active system helper, not every user-session
  daemon.

These are API and fixture-level compatibility checks, not a mixed-version physical installation test.

## Guardian state and telemetry freshness

The idle Guardian state is now `unarmed`, rather than `firmware_auto`. Successful recovery is
reported as `driver_reported_auto`, reflecting verified driver readback without implying
independent firmware confirmation. The Cooling page shows the selected channel's driver mode and
states that this backend cannot establish hardware sample age.

hwmon values are collected by the application at a monotonic timestamp, but the current provider
does not receive the hardware's last-update time or validity bit. A successful repeated value may
be a valid unchanged measurement or a cached stale value. The kernel hwmon ABI documents
`update_interval` as the interval at which a chip updates readings; it is not a per-sample
timestamp or validity report ([hwmon sysfs interface](https://docs.kernel.org/hwmon/sysfs-interface.html),
[hwmon sysfs ABI](https://github.com/torvalds/linux/blob/master/Documentation/ABI/testing/sysfs-class-hwmon)).
Numeric RPM is still shown as recently collected telemetry, with the source-age limitation in its
diagnostic reason.

The helper now treats source age as unverified for the existing hwmon temperature/RPM contract.
Custom-curve supervision readiness fails closed until a backend supplies source-side freshness
evidence. If a custom marker is nevertheless active, repeated successful-but-unageable samples
degrade supervision and trigger the existing Auto recovery after the configured debounce. Missing
or invalid hardware identities and terminal-temperature conditions retain their immediate
recovery behavior. The session daemon also treats RPM telemetry without an explicit verified
source-age guarantee as insufficient for an owned curve.

No component coverage claim is added. Per-core CPU maximum, GPU hotspot/junction, VRAM, VRMs,
motherboard/chipset, memory, storage, and all shared thermal paths remain unverified unless a
stable semantic source is explicitly mapped. No firmware fan floor or model-specific stall
threshold is inferred from fixtures.

## Remaining limits

- The guardian and watchdog still share the privileged helper process. A blocked synchronous
  kernel/sysfs operation can stall guardian progress; systemd restart cannot cancel an operation
  already blocked in the kernel.
- The watchdog and systemd start-rate limit reduce the impact of process failure but cannot
  provide independent thermal control or guarantee recovery after repeated restart exhaustion.
- `/run` recovery state is volatile across reboot, power loss, kernel panic, and OS/firmware
  transitions. Firmware cooling behavior in those cases remains physically unverified.
- The driver's Auto mode readback is not independent firmware confirmation.
- The production custom-curve write allowlist remains empty. Gate C remains deferred. Candidate
  `.4` remains installed; this source change is not an installation or physical acceptance.

## Offline validation

Focused tests use isolated fixtures and mocked state:

- Complete CPU/GPU/Mid mode-2 readback yields a routine no-op without changing fixture values.
- Missing channels and unknown IDs fail closed without writes.
- Emergency recovery still sends the reset command even when mode 2 was already reported.
- UI eligibility mirrors no-op readiness and keeps marker recovery available.
- Successful but source-age-unverified samples enter degraded state and request recovery; missing
  temperature remains unavailable rather than being converted to zero.
- Guardian idle and post-recovery states do not conflate unarmed with driver-reported Auto.

These tests establish software behavior under fixtures only. They do not validate ASUS firmware,
fan movement, cooling performance, or recovery on physical hardware.
