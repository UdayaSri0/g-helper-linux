# G615JMR supervised fan validation plan

This procedure is for the ASUS ROG Strix G16 G615JMR only. It is preparation, not permission to
write hardware. The installed allowlist remains empty. Do not copy values or approval to another
model, BIOS, kernel, fan channel, or operating system.

## Recorded target and artifacts

Previously observed identity: board `G615JMR`, BIOS `G615JMR.320`, Ubuntu 26.10, kernel
`7.3.0-15-generic` (`7.3.0-15.15`), Core i7-14650HX, and GeForce RTX 5060 Laptop GPU. Re-read all
identifiers at every gate; a mismatch stops the procedure.

Gate A passed: the reviewed Phase 3B `amd64` candidate `0.5.0+phase3b.20261211.4` is installed.
Its SHA-256 is `0c4e3fad13048bd258abffca6de2221c7bcb04a2891988a4198f5f9a6589e865`, built from source
commit `ddff56f876962d83edf5aa807049125c2040aa48`. The official v0.5.0 rollback package retained
outside this repository has SHA-256
`fd9819f40e2e68d6886294d78500c3d4d3045a713d63d31e69f5ccf980ea78e9`. It is the official v0.5.0
asset from the [official v0.5.0 release](https://github.com/UdayaSri0/g-helper-linux/releases/tag/v0.5.0),
not a reconstructed package. Both package hashes and metadata were rechecked; `dpkg -V rog-helper`
reported no modified package files. The owner-provided root-only check reported `MARKER_ABSENT`; repeat
it immediately before any Gate C operation. Runtime and visual Gate B acceptance is complete for `.4`,
including the final Setup & Access Permissions and Hardware Support review. This records read-only
acceptance only; it does not validate custom cooling. Package artifacts remain outside this repository.
A source change requires a separately versioned candidate and separate installation approval.

## Gate A — `.4` candidate installation (passed)

Candidate `.4` was built from source commit `ddff56f876962d83edf5aa807049125c2040aa48`, passed
package validation, and is installed and verified. No further installation is needed. The rollback
artifact and its verification are documented above; a separate approval is required before rollback.

If a separately approved rollback becomes necessary, use the exact retained official package:

```sh
sudo apt install --allow-downgrades /path/to/rog-helper_0.5.0_amd64.rollback.deb
```

Package hooks may reload systemd and restart an already-active privileged helper. Read the package
and maintainer-script diff first. Do not use `dpkg --force`, change unit files by hand, or install
the package if the rollback file or the original service state is unavailable.

## Gate B — read-only acceptance (passed)

Make no fan changes. Record output and timestamp for any remaining read-only checks:

```sh
uname -a
cat /sys/class/dmi/id/{sys_vendor,product_name,product_version,board_vendor,board_name,bios_vendor,bios_version}
dpkg-query -W rog-helper
systemctl status rog-helper-privileged.service --no-pager
rog-helper setup-check
rog-helper privileged-status
rog-helper fan-caps
rog-helper fans
rog-helper sensors
rog-helper hardware-report
```

The installed package is `.4`; package integrity passed. The owner supplied a fresh root-only
`MARKER_ABSENT` result and verified the running privileged executable hash matches the installed
candidate. Runtime checks confirm compatible helper/API and session daemon, an active privileged
service with an effective 15-second watchdog, 5-second restart delay, five starts per 300 seconds,
zero restarts, and guardian status `firmware_auto`, available and unarmed, with zero recovery
attempts. A current read-only snapshot reports CPU/GPU temperatures, recognized CPU/GPU/Mid fan RPM,
and enable mode 2 for all three ASUS channels. Eight-point curves remain readable. Custom curve Apply
remains blocked by the exact-hardware physical-validation policy. `Type=dbus` allows normal idle exits;
an inactive service with a successful result and zero restarts is not by itself a failure. The
unidentified ACPI RPM endpoint remains telemetry-only. Owner screenshots accept the Cooling, Lighting,
and Setup & Access pages, including permissions and hardware support. The RGB hardware row label
“Available” is a non-blocking wording issue; the separate RGB write state correctly says physical
validation is required. No GUI operation or hardware write was performed for this review.

The Dec 15 final preflight rechecked the installed unit against its package manifest: `NeedDaemonReload=no`,
no drop-ins, and no systemd delta override. The helper was inactive before the owner-authorized,
read-only D-Bus status activation; this is normal for a `Type=dbus` on-demand service. After activation,
systemd reported it active with the expected 15-second watchdog, 5-second restart delay, five starts
per 300 seconds, and zero restarts. No daemon reload or service reconfiguration was performed. The
session daemon was also active and API-compatible. The owner supplied `MARKER_ABSENT` immediately
before activation; Guardian status afterward was `firmware_auto`, available, unarmed, with zero
recovery attempts. Repeat the root-only marker check immediately before any Gate C click; do not
clear or modify a present marker.

One `setup-check` invocation reported an `nvidia-smi` timeout. A bounded direct query then succeeded,
the application sensor reported a GPU temperature, and the GPU PCI functions reported active. This
was a transient query failure, not evidence of a suspended GPU or persistently missing telemetry.
Treat any recurrence as a stop condition and require fresh working CPU and GPU readings immediately
before the operation.

### Diagnostic caveats found by source review

- The permission matrix's `fan_auto` row reuses custom-curve authorization fields. Because exact
  physical validation intentionally keeps custom curve writes closed, it reports `can_apply=false`
  and `privileged_helper_ready=false` even though verified Auto restoration is supported. This is a
  reporting false negative; it does not gate the Cooling button or helper Auto method. Gate C must
  rely on fresh helper/API and semantic-channel readiness, not that matrix row.
- `Keyboard brightness writes: Writable` describes effective Apply capability, while direct sysfs
  access can be false and PolicyKit is requested on Apply. The UI states the authorization requirement.
- Lighting diagnostics derive a “no Aura/RGB backend” warning from `supports_rgb=false`, although
  native Aura is detected and writes are withheld for physical validation. This is stale warning text.
- A legacy asusd note says profile/charge controls are disabled even when the standard battery
  threshold fallback is selected and administrator Apply is available. The charge fallback is
  reported separately and remains validated.

These are diagnostic/reporting caveats, not alternate write routes. Do not loosen permissions or the
physical-validation gate. The fan Auto matrix mismatch does not gate the typed Auto helper route.
Preserve any report in redacted form; do not commit serials, hardware UUIDs, or private diagnostic
dumps.

## Gate C — deferred after independent safety review

Gate C is **not authorized**. The owner has withheld approval pending independent safety review. Keep
the installed `.4` candidate and the production custom-curve allowlist unchanged. The proposed GUI
action, if a maintainer later determines that it has sufficient validation value and the owner
separately approves it, is **Cooling → Fan Curve Preview → CPU → Restore Auto / BIOS**. Do not use
Safe Controls **Return to Auto**, which selects all recognized ASUS channels.

The application route passes `SetFanAuto("asus-wmi:cpu")` and the provider selects the verified CPU
curve channel. It excludes the unidentified ACPI endpoint. However, the exact installed Ubuntu
7.3.0-15.15 ASUS WMI source shows that the backend writes `3` to `pwm1_enable`, whose semantics are
“Auto + reset the fan curve data to defaults.” This machine exposes the driver's
`throttle_thermal_policy` interface and reports the Balanced platform profile. With that interface
available, the kernel handler reapplies the **global current thermal profile** and clears its cached
enabled flags for CPU, GPU, and Mid. The GUI's CPU semantic target therefore does not establish a
CPU-only physical effect. The operation is not just a no-op confirmation of current mode 2.

The kernel's `pwm_enable` show method reports an in-memory enabled flag. A post-operation mode 2 would
not independently confirm firmware acceptance. The exact operation's hardware effect, including how
the global profile reapplication affects the shared cooling system on this model, remains unknown.
Because all three recognized fans already report Auto, the experiment would provide limited evidence
about the UI/API/authorization route and ordinary telemetry continuity. It would not validate recovery
from active custom cooling, independent firmware readback, or an isolated CPU-only fan action. The
independent review recommends keeping Gate C deferred unless a concrete validation need justifies
these effects and maintainers review the global-profile behavior.

If Gate C is reconsidered, revalidate exact machine identity, fresh CPU/GPU telemetry and all three
RPMs, mode 2 for every recognized channel, helper/API and guardian readiness, and an absent recovery
marker immediately before any action. Explicit owner approval for that single operation is required.
Record authorization and UI result, but treat mode readback as driver-cache evidence only. Stop on
identity drift, stale or missing telemetry, unexpected RPM behavior, rising temperature, service or
guardian error, or authorization failure; do not retry. Preserve diagnostic and recovery state and
follow the documented safe shutdown guidance if cooling becomes unsafe.

## Gate D — future conservative custom-curve experiment

This gate is not enabled by the Phase 3A candidate. The production custom-write allowlist is empty,
and there is no developer bypass. Do not attempt it until Auto behavior has passed Gate C, a
maintainer has independently reviewed actual G615JMR evidence, a conservative eight-point curve and
hardware-specific thermal/RPM boundaries have been approved, and a separately scoped supervised
write mechanism has been reviewed and explicitly authorized. Apply only one channel/operation at a
time, maintain direct telemetry and recovery supervision, and restore Auto immediately on uncertainty.

## Gate E — separately approved lifecycle tests

Under separate human approval, validate helper restart, process interruption, session-daemon exit,
suspend/resume, normal shutdown, warm reboot, cold boot, unexpected interruption if safely
controlled, and firmware/OS transition behavior. Verify observed cooling, helper recovery state, and
readback after each event. `/run` recovery markers are volatile; do not assume they survive reboot.
Do not intentionally cause a kernel panic or remove power as a test.

## Gate F — evidence review and hardware approval

Submit the exact package hashes, Git commit, API version, BIOS/kernel identity, sensor and channel
mapping, timestamped temperatures/RPM, raw relevant readbacks, each operation's result, and recovery
observations for independent maintainer review. Only after that review may maintainers consider a
machine-specific production record. Simulations, a successful write, or this procedure itself are
not approval evidence.

See [Thermal safety and fan recovery](THERMAL_SAFETY.md) for software guarantees and limitations.
