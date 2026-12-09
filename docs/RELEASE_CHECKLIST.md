# Release Checklist

Storage acceptance requires fixture tests and real hardware comparison of
drive count, model/capacity, I/O, volume usage, temperature source, and SMART
without a benchmark or write load. Record missing backend and Flatpak limits
using [Storage Management](STORAGE_MANAGEMENT.md).

Use this checklist before calling the repository release-ready.

Current integration review: [FINAL_INTEGRATION_REVIEW.md](FINAL_INTEGRATION_REVIEW.md).
Historical walkthrough: [releases/v0.3.1-readiness.md](releases/v0.3.1-readiness.md).
Unchecked items remain unverified even when the audit records partial automated coverage.

A future release needs a passing validation run against its final candidate. The workspace
package version, rather than a Git commit subject, determines artifact identity.
Unchecked installed-runtime, cross-distro, and real-hardware items remain
explicit known limitations and must not be presented as validated support.

## v0.5.0 Candidate Acceptance

The current integrated `Dev` candidate is
`118c344ac40adefe3791b4632e8c9ed518695323`. PR #195 and PR #197 are merged.
Integrated [CI](https://github.com/UdayaSri0/g-helper-linux/actions/runs/48015959569),
[Native acceptance](https://github.com/UdayaSri0/g-helper-linux/actions/runs/48015957545),
and [Cargo Security Audit](https://github.com/UdayaSri0/g-helper-linux/actions/runs/48124664391) passed on this exact SHA. The Native run passed the production GTK CPU power-card test; the security run used the current advisory database and preserved vulnerable-fixture rejection. Repeat applicable validation after any candidate change. Until release artifacts are built, do not publish checksum values or claim those final artifacts have passed validation.

Record each item as `PASS`, `FAIL`, `BLOCKED`, or `NOT RUN`; keep automated,
manual, and hardware evidence separate. The current hardware-validation ledger
contains no complete machine record.

The integrated candidate's exact-head automated evidence, safely disabled
Aura disposition, private-session evidence, and numbered acceptance ledger are
recorded in [v0.5.0 candidate acceptance](releases/v0.5.0-acceptance.md). The
ledger is 42 PASS, 0 FAIL, 0 NOT RUN, 0 BLOCKED. The checkboxes below refer to
that ledger and retain its evidence attribution. The exact integrated binary has
not been relaunched in a new desktop session after these merges; package, main
integration, and publication gates still require maintainer approval and
verification.

### Isolated desktop acceptance

- [ ] Build the exact candidate using the configured Cargo target directory and launch its binaries directly; do not replace or activate the installed application
- [ ] Use a disposable `XDG_CONFIG_HOME` and `XDG_DATA_HOME`, a private session bus, and no real privileged hardware-write services
- [x] Application startup, page navigation, light/dark themes, narrow-window layout, and About version/update links — accepted in official ledger rows 1–7 with historical candidate attribution preserved.
- [x] Dashboard and CPU power cards show watts, preserve real zero, and reject missing, invalid, stale, or disconnected samples; production GTK regression passed on integrated `118c344` in Native acceptance run [48015957545](https://github.com/UdayaSri0/g-helper-linux/actions/runs/48015957545). GPU history remains separately covered by integrated regression tests.
- [x] Battery: design and full-charge capacity appear only for valid matching energy or charge pairs and retain Wh versus mAh units — official ledger rows 11–13.
- [x] Storage: verified geometry and unallocated space are distinct; uncertainty is not drawn as verified free space; operation previews remain read-only — official ledger rows 14–19.
- [x] Diagnostics: new redacted Markdown export, report inspection, cancellation, and Save recovery — official ledger rows 20–23; maintainer-reported candidate attribution is retained.
- [x] Diagnostics: existing destination preservation and report redaction — official ledger rows 21 and 24–25; maintainer-reported candidate attribution is retained.
- [x] Settings Backup: save a new TOML file, inspect persisted settings and forward-compatible fields, and verify private permissions (0600 on Unix) — integrated `e70746f`, exact-path export, one persisted profile, TOML/AppConfig equality; see the acceptance record.
- [x] Settings Backup: export with at least one persisted saved profile and verify it is included by the application parser; separately confirm an unsaved draft is excluded — integrated `e70746f`, see the acceptance record.
- [x] Settings Backup: cancellation, existing-destination preservation, and button recovery — official ledger rows 29–31; historical candidate attribution is retained.
- [x] Settings backup has no preferences, automation, autostart, or privileged side effects — official ledger row 32.
- [x] With startup-minimized enabled and no watcher on the isolated bus, confirm the main window remains visible — maintainer-observed PASS on integrated `e70746f`; see [candidate acceptance evidence](releases/v0.5.0-acceptance.md#tray-startup-retest-2026-12-04)
- [x] With Minimize to tray selected and no usable watcher, confirm the window close button and Ctrl+W do not strand or hide the window — maintainer-observed PASS; see [candidate acceptance evidence](releases/v0.5.0-acceptance.md#tray-startup-retest-2026-12-04)
- [x] Confirm unavailable-tray status is explained and the saved close preference is unchanged — maintainer-observed and config-verified PASS; see [candidate acceptance evidence](releases/v0.5.0-acceptance.md#tray-startup-retest-2026-12-04)
- [x] Verify explicit Ctrl+Q exits regardless of tray state; perform it last in the manual sequence — maintainer pressed Ctrl+Q last; GUI and isolated daemon exit verified; see [candidate acceptance evidence](releases/v0.5.0-acceptance.md#tray-startup-retest-2026-12-04)
- [x] Tray fixture: verify item registration, menu activation/navigation, host loss, and hidden-window restoration with the private watcher/host fixture — integrated hosted native acceptance; this is automated fixture coverage, not real GNOME tray acceptance.
- [x] Tray navigation and hidden-window restoration observed by maintainer in GNOME on the actual candidate; see the attributed rows 41–42 in `docs/releases/v0.5.0-acceptance.md` (no independent screenshot/process manifest retained)
- [x] Verify light appearance with an isolated per-process theme override, without adding a theme selector or changing desktop configuration — maintainer-observed PASS on integrated `e70746f`.
- [x] Shortcuts/help: page navigation, `Ctrl+W`, explicit `Ctrl+Q`, `F1` help, and editable-control text keys — official ledger rows 34–40 with historical/current attribution retained.
- [x] Close-to-tray behavior and explicit Quit remain distinct — unavailable-tray close stayed accessible and explicit Ctrl+Q exited; see [candidate acceptance evidence](releases/v0.5.0-acceptance.md#tray-startup-retest-2026-12-04)

### Release-only status

- [ ] Workspace, Debian, RPM, Arch, AppStream, Flatpak source, About-page, and release workflow versions agree on 0.5.0
- [ ] The final release-publish environment policy allows exactly `v0.5.0` and retains the administrator-bypass restriction; this policy change is performed by the maintainer at the release boundary
- [ ] Verify actual DEB, RPM, AppImage, tarball, standalone binary, manifest, and provenance inventory from the release workflow
- [ ] Verify each artifact's metadata, architecture, payload, permissions, exact checksum entry, and build provenance before publication

At the release boundary, after the candidate is accepted and its verified
`main` commit is ready, open **Repository Settings → Environments →
`release-publish` → Deployment branches and tags**. Keep custom branch/tag
policies enabled, remove the existing exact tag rule `v0.4.1`, and add one
exact **Tag** rule, `v0.5.0`. Remove any extra branch or tag rules. Do not use
a wildcard. Keep administrator bypass disabled, save, reload the environment,
and confirm the saved policy still contains only `v0.5.0` before creating any
release tag. The release workflow's `verify-release-environment` job fetches
the saved environment policy and runs `check-release-environment.py` against
the exact tag; require that job to pass before publication. Do not change this
environment while the candidate PR is still under review.

## Documentation

- [ ] `README.md` reflects the current implementation and does not overstate hardware support
- [ ] `docs/ARCHITECTURE.md` matches the real runtime architecture
- [ ] `docs/BUILD.md` matches the current build and run flow
- [ ] `docs/ROADMAP.md` does not describe already implemented features as future work
- [ ] `docs/GUI_SPEC.md` and `docs/UI_PAGES.md` match the real UI
- [ ] `docs/DBUS_API.md` matches the current daemon API
- [ ] `docs/PROVIDER_MATRIX.md` matches the current provider layer
- [ ] `docs/PERMISSIONS.md` matches the current trust and write-access boundaries
- [ ] `docs/TROUBLESHOOTING.md` covers the current failure modes with practical steps
- [ ] `docs/HARDWARE_SUPPORT.md` honestly distinguishes recorded evidence from untested scenarios
- [ ] `docs/HARDWARE_VALIDATION_TEMPLATE.md` is still suitable for new machine records

## Cargo Metadata

- [ ] workspace and crate metadata reviewed
- [ ] package names are correct
- [ ] version numbers are correct
- [ ] license metadata is correct
- [ ] repository metadata reviewed
- [ ] author / maintainer metadata reviewed

Current repository note:

- the About page now reads version, license, authors, and repository URL from Cargo metadata, and derives maintainer/source metadata from the repository URL when possible, so manifest drift will show up directly in the UI
- the workspace version is now the packaging source of truth for all crates and release assets

## Icons and Assets

- [ ] desktop entry reviewed
- [ ] icon names reviewed
- [ ] actual icon assets reviewed
- [ ] any About-page source metadata reviewed

Current repository note:

- `assets/logo.png` is the master logo source, and the generated hicolor icon set is produced into `packaging/desktop/icons/hicolor/`; release review should verify that those icons, the Fans tab symbolic icon under `crates/rog-ui/assets/icons/hicolor/scalable/actions/`, the desktop entry, the AppStream metadata, the `.deb`, the `.rpm`, the AppImage, and the tarball flow all agree on the expected icon names

## Service and Packaging Files

- [ ] `packaging/systemd-user/rog-helperd.service` reviewed; it is `Type=dbus`, owns only
  `io.github.roghelper.Daemon`, and uses the packaged unprivileged daemon
- [ ] `packaging/systemd-system/rog-helper-privileged.service` reviewed against `PRIVILEGED_SECURITY_REVIEW.md`
- [ ] root-only `packaging/udev/60-rog-helper-aura.rules` and helper `DeviceAllow`/`BindPaths` reviewed; confirm no user access mode/group/uaccess tag is added
- [ ] system-D-Bus activation/policy and all five PolicyKit actions reviewed, including Auto-only `fans.recover`
- [ ] privileged binary is root-owned, executable, and not group/world-writable in each native package
- [ ] `packaging/scripts/validate-package-payload.py` passes for the staged Debian tree and final
  `.deb`; no `@PRIVILEGED_EXEC@` or other template token remains
- [ ] `rog-helper privileged-status` confirms helper API compatibility plus udev rule, exact Aura
  descriptor/protocol, and a valid `/dev/rog-helper-aura` alias on the target
- [ ] `packaging/desktop/rog-helper.desktop` reviewed
- [ ] `packaging/dbus-session/io.github.roghelper.Daemon.service` reviewed; `Exec` is the
  unprivileged daemon fallback and `SystemdService` names only `rog-helperd.service`
- [ ] `packaging/metainfo/io.github.roghelper.UI.metainfo.xml` reviewed
- [ ] `packaging/arch/PKGBUILD` reviewed
- [ ] `packaging/arch/.SRCINFO` reviewed
- [ ] `packaging/arch/rog-helper.install` reviewed
- [ ] `packaging/flatpak/io.github.roghelper.UI.yml` reviewed
- [ ] `packaging/flatpak/cargo-sources.json` reviewed
- [ ] `packaging/flatpak/flathub.json` reviewed
- [ ] `packaging/flatpak/README.md` reviewed
- [ ] `packaging/scripts/build-deb.sh` reviewed
- [ ] `packaging/scripts/build-rpm.sh` reviewed
- [ ] `packaging/scripts/build-flatpak.sh` reviewed
- [ ] `packaging/scripts/build-tarball.sh` reviewed
- [ ] `packaging/scripts/build-appimage.sh` reviewed
- [ ] `packaging/scripts/build-release-assets.sh` reviewed
- [ ] user-service install flow tested
- [ ] `ExecStart` / `Exec` paths are valid for the release target
- [ ] each documented download fetches both the exact artifact and its version-matched SHA256 manifest; exact artifact checksum verifies from an empty directory

Current repository note:

- `.deb` and `.rpm` builds render absolute daemon paths under `/usr/bin`, while prefix tarballs and AppImage bundles keep a `PATH`-based daemon exec for non-`/usr` installs

## Build, Test, and Static Checks

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo build --workspace`
- [ ] `cargo test --workspace`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `python3 packaging/scripts/check-release-metadata.py`
- [ ] Debian package builds and `dpkg-deb --contents` confirms privileged integration ownership/modes

Important note:

- CI is configured to run these checks plus package-build smoke tests, and tagged releases are built by `.github/workflows/release.yml`

## Manual Runtime Verification

- [ ] daemon starts successfully
- [ ] UI starts successfully
- [ ] session DBus service is visible
- [ ] diagnostics CLI runs successfully
- [ ] tray behavior verified on the target desktop environment
- [ ] launcher icon resolves correctly after install
- [ ] warning banner wording and Diagnostics page feel intentional rather than broken
- [ ] disabled quick controls still show a clear human-readable reason
- [ ] About page update/support actions verified with a working browser

## Hardware Validation Evidence

This section is only complete when evidence is committed and reviewable.

- [ ] every tested machine has a completed record based on `docs/HARDWARE_VALIDATION_TEMPLATE.md`
- [ ] every machine record includes tested date and tester
- [ ] every machine record includes model, distro, kernel, desktop environment, CPU, GPU, `asusd` version, and `supergfxd` version
- [ ] every machine record includes startup results for daemon, UI, tray, and diagnostics CLI
- [ ] every machine record includes results for profile control, GPU mode control, battery limit, keyboard backlight, CPU telemetry, CPU write controls, and fan telemetry
- [ ] command evidence is attached or summarized for `services`, `dbus`, `sensors`, `caps`, and session DBus introspection
- [ ] screenshot or text evidence is attached for relevant Dashboard, CPU, GPU, Diagnostics, and Lighting states
- [ ] `docs/HARDWARE_SUPPORT.md` lists recorded machines and does not imply evidence that has not been captured

## Scenario Coverage Review

Every row below should be marked either:

- covered by a real machine record, or
- explicitly `Untested`, or
- explicitly `Not represented in current test fleet`

- [ ] `asusd` missing flow
- [ ] `supergfxd` missing flow
- [ ] CPU readable-but-not-writable flow
- [ ] CPU writable flow
- [ ] keyboard backlight readable-but-not-writable flow
- [ ] fan count `0`
- [ ] fan count `1`
- [ ] fan count `2`
- [ ] fan count `3+`
- [ ] hybrid CPU topology with physical cores != logical threads

## Feature Verification

- [ ] telemetry dashboard verified
- [ ] CPU page telemetry verified
- [ ] CPU page shows physical-core count separately from logical-thread rows
- [ ] CPU page shows all logical CPUs in deterministic order
- [ ] CPU write controls verified where supported
- [ ] CPU page verified to avoid fake permission-repair actions when writes are blocked
- [ ] CPU Diagnostics verified for structured access states, sysfs paths, and suggested checks
- [ ] GPU mode read/write verified where supported
- [ ] ASUS profile read/write verified where supported
- [ ] battery charge-limit read/write verified where supported
- [ ] keyboard backlight brightness verified where supported
- [ ] Native Aura RGB writes are unavailable while physical validation is absent, and the UI explains why
- [ ] Direct privileged native Aura requests reject before PolicyKit authorization and HID access; tests establish zero native HID writes
- [ ] Native target discovery/diagnostics remain available; compatible asusd RGB and independent keyboard brightness are preserved
- [ ] G615JMR physical effect validation remains `NOT RUN` until every advertised mode is human-observed and recorded under #63; `accepted_no_readback` alone is not success evidence
- [ ] Unknown ASUS PID/interface/descriptor and multiple matching devices remain diagnostic-only and produce no write
- [ ] dynamic fan telemetry verified against detected `fan_rows`
- [ ] Diagnostics page copy flow verified
- [ ] About page metadata verified
- [ ] packaged window / tray icon naming verified
- [ ] About page support links verified
- [ ] helper killed during fan operation restores Auto after systemd restart
- [ ] helper missing/unavailable does not break telemetry or UI startup
- [ ] PolicyKit success, denial, cancellation, and missing-agent flows verified
- [ ] malformed and out-of-range system-D-Bus requests are rejected without writes
- [ ] disappearing CPU/fan/lighting/battery endpoint returns failure and refreshes actual state
- [ ] manual update check verified
- [ ] safe update fallback verified for unsupported install methods

## Release Readiness Notes

Review and explicitly record:

- what is implemented and stable enough to advertise
- what is still evolving
- what is intentionally not part of the release

Current repository note:

- the exact ASUS WMI eight-point fan-curve backend is implemented, but generic manual fan duty,
  RPM-target, and boost writes remain unsupported; compatible asusd RGB is supported under its exact
  contract while native G615JMR RGB writes are intentionally disabled pending supervised physical
  validation tracked by #63. Native discovery/diagnostics remain; physical validation is not complete.
  ARGB/zones/per-key and broader hardware coverage are not claimed

## Final Sign-Off

- [ ] docs, code, and packaging reviewed together
- [ ] known limitations documented
- [ ] follow-up issues captured for remaining gaps
