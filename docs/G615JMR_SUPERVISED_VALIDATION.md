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
reported no modified package files. The latest owner-provided root check reported `MARKER_ABSENT`,
but repeat it immediately before Gate C. Current read-only runtime checks report compatible helper/API
and session daemon, the configured watchdog, all three recognized ASUS channels in enable mode 2,
readable curves, current CPU/GPU telemetry, and custom fan writes still blocked. Owner-reported `.4`
screenshots confirm the Cooling overview and upper Lighting and Setup & Access sections. The lower
Setup & Access Permissions and Hardware Support sections remain unverified. Do not proceed to Gate C
until those sections are reviewed, the fresh marker check passes, and separate Gate C approval is
obtained. Package artifacts remain outside this repository. A source change requires a separately
versioned candidate and separate installation approval.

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

## Gate B — read-only acceptance (runtime passed; lower Setup & Access review pending)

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

The installed package is `.4`; package integrity passed. The owner supplied a root-only absent-marker
result. Current read-only checks confirm compatible helper/API, active session daemon, active privileged
service with a 15-second watchdog, 5-second restart delay, five starts per 300 seconds, zero restarts,
and guardian status `firmware_auto`, unarmed, with zero attempts. The current machine reports CPU 60°C,
GPU 44°C, CPU/GPU/Mid fan RPM 2200/2500/2300, and mode 2 for each recognized ASUS channel. Custom
curve Apply remains blocked. `Type=dbus` allows normal idle exits; an inactive service with a
successful result and zero restarts is not by itself a failure. The unidentified ACPI RPM endpoint is
not controllable. Owner-reported `.4` screenshots visually accept the Cooling overview and upper
Lighting/Setup sections; the lower Setup & Access Permissions and Hardware Support sections still
need review. Repeat the root-only marker check before Gate C; unprivileged inspection cannot read the
root-only `/run/rog-helper` directory.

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

These are diagnostic/reporting defects, not alternate write routes. Do not loosen permissions or the
physical-validation gate. The fan Auto mismatch is understood for Gate C eligibility, but lower Setup
screenshots and a fresh root-only marker check remain necessary. Preserve any report in redacted form;
do not commit serials, hardware UUIDs, or private diagnostic dumps.

## Gate C — separately approved Auto restoration experiment

Proceed only after Gate B passes and a human separately authorizes this physical test. Reconfirm the
exact machine, BIOS and kernel; fresh CPU/GPU temperatures and all three fan RPMs; enable-mode readback
2 for CPU/GPU/Mid; an absent recovery marker; compatible, running helper/API; and available guardian.
The current read-only readings are CPU 60°C, GPU 44°C and CPU/GPU/Mid 2200/2500/2300 RPM, but refresh
them immediately before the operation.

For the first, smallest-scope test, select the **CPU** tab in Fan Curve Preview and click **Restore
Auto / BIOS** once. That selected-channel button queues `SetFanAuto("asus-wmi:cpu")`; it targets only
the verified ASUS CPU channel. It does not target GPU, Mid, or the unidentified ACPI endpoint. The
separate Safe Controls **Return to Auto** button queues an empty target and resets every recognized,
verified ASUS Auto channel; do not use it for this single-channel experiment. Both operations are
hardware writes even when current mode is already Auto; the implementation does not skip the write.

The session daemon uses the verified hwmon Auto backend and falls back to the typed privileged helper
when direct access is denied or a marked custom channel is owned. The helper revalidates the semantic
fan ID and verified endpoint, then requests interactive PolicyKit action
`io.github.roghelper.fans.control` on the explicit click. It writes the ASUS Auto reset command and
checks enable readback; the driver is expected to report mode 2 after the command (the fixture also
accepts 3). A successful method return alone is not physical validation. The whole-set recovery path
verifies all recorded channels before clearing an armed marker; a selected-channel Auto request
disarms only that channel after its readback, leaving any other recorded IDs armed. This experiment
requires the marker absent and must not arm or clear one.

Record operator approval and timestamp, the selected CPU tab, PolicyKit result, displayed operation
result, CPU mode readback, all three RPMs and CPU/GPU temperatures immediately and over the following
minutes. Stop on identity drift, stale or missing telemetry, mode other than 2, unexpected RPM loss,
rising temperature, lost helper/guardian readiness, authorization denial, or operation error. If the
operation fails, do not retry; stop demanding workloads, preserve recovery state and diagnostics,
follow critical recovery instructions, and shut down safely if temperatures continue rising. Since all
fans already report Auto, this test cannot prove recovery from an active custom curve.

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
