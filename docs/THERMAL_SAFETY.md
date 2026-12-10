# Thermal safety and fan recovery

## Current safety boundary

The production ASUS custom-curve write allowlist is empty. Readable curve values and a reachable
API-v3 helper do not authorize writes. A hardware record must include an exact fan identity,
high-temperature and terminal-duty envelope, and minimum RPM evidence before the record can be
accepted. Fixtures remain test-only.

The helper's `fans.recover` method is a typed Auto-only operation. It derives channels from its
root-owned `/run/rog-helper/fan-control-active` marker, validates semantic ASUS fan IDs, and does
not request interactive authorization. After issuing Auto, the helper now rereads each recorded
channel and clears the marker only when the ASUS driver reports Auto mode for every channel. This
is a driver-cache readback, not proof that firmware accepted the operation or that physical fan
speed changed.

The privileged helper remains resident while the marker exists. It monitors active channels once
per second, using direct hwmon reads and the per-record terminal temperature and minimum RPM
threshold. Missing, invalid, ambiguous, or unapproved telemetry enters a degraded state; after
three consecutive samples the helper requests Auto recovery. A temperature at the record's terminal
threshold or a recorded RPM floor violation while cooling is expected requests recovery immediately.
Zero RPM below the record's cooling threshold is not treated as a stall. Recovery is retried at most
three times during one helper run; unresolved failures retain the marker and lock out further custom
curve operations. systemd restarts the helper after process failure, and startup tries marker-gated
recovery again.

On logind `PrepareForSleep(true)`, the helper attempts marker-scoped Auto recovery without PolicyKit
interaction. Curves are not reapplied after resume. If the signal subscription is unavailable, this
pre-suspend guarantee is unavailable; `Restart=on-failure` is not a systemd watchdog.

## Known limits

The hwmon ABI provides no portable sensor sample timestamp. The helper timestamps each successful
direct read with its monotonic polling cycle and debounces consecutive read failures, but cannot
detect a kernel sensor driver returning a stale value while reads continue to succeed. The record's
minimum RPM threshold is required before an approved write can be used; the current machine has no
such approved record. The exact CPU/GPU sensor identity must be included in a future hardware record
before this guardian can authorize that machine; current role-level hwmon aggregation is not enough
to establish that mapping.

The recovery marker is runtime state under `/run`. It survives ordinary process restart and systemd
service restart, but not reboot by design. ASUS WMI kernel readback reflects the driver's cached
curve and enable state; it does not read firmware state back. Reboot, cold boot, and suspend behavior
must be physically observed under supervision before production writes are approved.

## Kernel contract checked for the target

The target reports Ubuntu kernel `7.3.0-15-generic`, package version `7.3.0-15.15`. Ubuntu's
`linux-source-7.3.0` package at `7.3.0-15.15` was obtained from the Ubuntu 26.10 (`stonking`) archive.
The corresponding upstream source tag is `v7.3`, commit
`2085a735aad08911330c94c5ebd21407ba5cf216` (Ubuntu tag `Ubuntu-7.3.0-15.15`). The driver source is
`drivers/platform/x86/asus-wmi.c` (GPL-2.0-only). Its ASUS custom curve attributes are distinct
from generic PWM controls and use eight cached temperature/PWM pairs. The driver stages point
writes in cache and applies the packed curve when enable mode `1` is written. Mode `2` disables the
custom curve and returns to profile/Auto behavior; mode `3` also requests firmware defaults. The
driver converts 0..255 PWM values to whole WMI percentages, so the conversion is lossy. Readback is
of the driver's cache, not a firmware readback. Profile changes disable the custom curve.

The downloaded Ubuntu source package had SHA-256
`d684cce14481d05dfe8ed90dd14dd040da079eeb32bc64c1a26f7a7c76b5d07c`; the extracted Ubuntu driver
file had SHA-256 `3a35bf0da1dc019f7584fa6e6b818552d2520902e2b54a4dcc2ef78c6c27c37d`. Upstream v7.3
`asus-wmi.c` had SHA-256 `2fd68441ebeddb436f60abe6334887c5d1f92be0d9b45be2706ed6ed60caf123`. The Ubuntu
tree differs from upstream and adds `asus_wmi_eval_lock` around WMI firmware method evaluation; this
is a global firmware-method lock, not a curve-specific lock. Source was inspected only; the installed
kernel was not modified.

The installed kernel exposes no `*_floor_pwm` hwmon attributes. The minimum fan floor is therefore
unknown on this kernel. A kernel proposal documents that interface for a later kernel series; it is
not evidence that this target has a floor. No kernel files or settings were changed.

References: [Ubuntu linux-source package](https://packages.ubuntu.com/stonking/linux-source-7.3.0),
[Ubuntu kernel tag](https://git.launchpad.net/~ubuntu-kernel/ubuntu/+source/linux/+git/unstable/tag/?h=Ubuntu-7.3.0-15.15),
[Linux v7.3 ASUS WMI driver](https://github.com/torvalds/linux/blob/v7.3/drivers/platform/x86/asus-wmi.c),
[hwmon sysfs ABI](https://docs.kernel.org/hwmon/sysfs-interface.html),
[asusctl curve code (MPL-2.0)](https://github.com/OpenGamingCollective/asusctl/blob/main/rog-profiles/src/fan_curve_set.rs), and
[G-Helper ASUS ACPI code (GPL-3.0)](https://github.com/seerge/g-helper/blob/main/app/AsusACPI.cs).
The upstream projects were used for behavior research only; no code was copied.

## Supervised validation gate

Issues [#64](https://github.com/UdayaSri0/g-helper-linux/issues/64) and
[#65](https://github.com/UdayaSri0/g-helper-linux/issues/65) remain blocked on physical evidence.
The required order is: verify the exact machine and kernel; record fresh baseline temperatures and
RPM; verify the helper guardian and Auto readback; test Auto restoration under direct supervision;
then, only after separate approval, test one conservative custom curve. Record actual fan RPM,
temperatures, driver readback, profile transitions, interruption behavior, recovery result, and
suspend/resume/reboot behavior. Maintainer review must precede any production write record. This
documentation and simulated tests do not create or approve that record.
