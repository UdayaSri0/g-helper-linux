# G615JMR supervised fan validation plan

This procedure is for the ASUS ROG Strix G16 G615JMR only. It is preparation, not permission to
write hardware. The installed allowlist remains empty. Do not copy values or approval to another
model, BIOS, kernel, fan channel, or operating system.

## Recorded target and artifacts

Previously observed identity: board `G615JMR`, BIOS `G615JMR.320`, Ubuntu 26.10, kernel
`7.3.0-15-generic` (`7.3.0-15.15`), Core i7-14650HX, and GeForce RTX 5060 Laptop GPU. Re-read all
identifiers at every gate; a mismatch stops the procedure.

The Phase 3A development candidate is a locally built `amd64` DEB at version
`0.5.0+phase3a.20261210.1`, SHA-256
`1232ab3e2f3e3398e1e5bc192c2ea00985030b714e3c43bdec1cba6406bb6c84`. The exact v0.5.0 rollback
package is SHA-256
`fd9819f40e2e68d6886294d78500c3d4d3045a713d63d31e69f5ccf980ea78e9`. It is the official v0.5.0
asset from the [official v0.5.0 release](https://github.com/UdayaSri0/g-helper-linux/releases/tag/v0.5.0),
not a reconstructed package. Verify both files against those hashes before
installation. Keep both artifacts outside the repository and do not install automatically.

## Gate A — separately approved candidate installation

Before installing, confirm the candidate and rollback package identities:

```sh
sha256sum /path/to/rog-helper_0.5.0+phase3a.20261210.1_amd64.deb \
  /path/to/rog-helper_0.5.0_amd64.rollback.deb
dpkg-deb --field /path/to/rog-helper_0.5.0+phase3a.20261210.1_amd64.deb Package Version Architecture
dpkg-deb --field /path/to/rog-helper_0.5.0_amd64.rollback.deb Package Version Architecture
```

Only after a separate human approval, install the candidate:

```sh
sudo apt install /path/to/rog-helper_0.5.0+phase3a.20261210.1_amd64.deb
```

Rollback, if needed, uses the exact retained official package:

```sh
sudo apt install --allow-downgrades /path/to/rog-helper_0.5.0_amd64.rollback.deb
```

Package hooks may reload systemd and restart an already-active privileged helper. Read the package
and maintainer-script diff first. Do not use `dpkg --force`, change unit files by hand, or install
the package if the rollback file or the original service state is unavailable.

## Gate B — read-only acceptance

After installation, make no fan changes. Record output and timestamp for:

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

Confirm API v3 compatibility, helper service state, all three ASUS semantic channels, temperature
sensor identities and freshness, CPU/GPU/Mid RPM, curve readback, guardian status, recovery-marker
state, and competing fan-controller ownership. Unknown or stale data blocks progression. Record the
unidentified `PNP0C0B:00:fan1` separately; do not treat it as another controllable fan. Preserve a
redacted report without serial numbers. Stop if identity, service/API version, readback, thermal
telemetry, or recovery readiness differs from the reviewed baseline.

## Gate C — separately approved Auto restoration experiment

Proceed only after Gate B passes and a human separately authorizes this physical test. Record fresh
CPU/GPU temperatures and all recognized fan RPM immediately before the test. Use only the existing
Cooling page's **Restore Auto / BIOS** action for the recognized ASUS CPU, GPU, and Mid channels.
Do not issue raw sysfs, EC, ACPI, or arbitrary D-Bus writes. Record the displayed result, semantic
curve enable-state readback, RPM and temperature samples immediately and over the following minutes.
Require expected Auto readback and plausible observed firmware-controlled RPM behavior. A successful
write return or cached driver readback alone does not establish firmware acceptance. If readback or
telemetry is uncertain, stop and keep custom Apply disabled.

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
