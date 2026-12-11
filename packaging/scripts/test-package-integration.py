#!/usr/bin/env python3
"""Test RPM/Arch upgrade hooks and release checksums without running host services."""

from pathlib import Path
import os
import shlex
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class PackageIntegration(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="rog-helper-package-test-")
        self.root = Path(self.directory.name)
        self.log = self.root / "calls"
        self.env = dict(os.environ, ROG_HELPER_TEST_LOG=str(self.log))
        self.mock = self.root / "systemctl"
        self.mock.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$ROG_HELPER_TEST_LOG"\n')
        self.mock.chmod(0o755)
        (self.root / "udevadm").symlink_to(self.mock)
        self.env["PATH"] = f"{self.root}:{os.environ['PATH']}"

    def tearDown(self):
        self.directory.cleanup()

    def calls(self):
        return self.log.read_text() if self.log.exists() else ""

    def test_arch_upgrade_restarts_only_an_already_active_helper(self):
        script = shlex.quote(str(ROOT / "packaging/arch/rog-helper.install"))
        subprocess.run(["bash", "-c", f"source {script}; post_upgrade"], env=self.env, check=True, capture_output=True)
        self.assertIn("try-restart rog-helper-privileged.service", self.calls())
        self.assertNotIn("start rog-helper-privileged.service\n", self.calls().replace("try-restart", ""))

    def test_rpm_fresh_install_does_not_start_helper_but_upgrade_refreshes_it(self):
        spec = (ROOT / "packaging/rpm/rog-helper.spec.in").read_text()
        post = spec.split("\n%post\n", 1)[1].split("\n%preun\n", 1)[0]
        post = post.replace("/bin/systemctl", shlex.quote(str(self.mock))).replace("/bin/udevadm", shlex.quote(str(self.root / "udevadm")))
        subprocess.run(["sh", "-c", post, "rpm-post", "1"], env=self.env, check=True)
        self.assertNotIn("try-restart", self.calls())
        subprocess.run(["sh", "-c", post, "rpm-post", "2"], env=self.env, check=True)
        self.assertIn("try-restart rog-helper-privileged.service", self.calls())

    def test_checksums_include_all_native_assets_and_skip_unrelated_versions(self):
        import tomllib
        version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        names = ["rog-helper", "rog-helper-ui", "rog-helperd", f"rog-helper_{version}_amd64.deb", f"rog-helper-{version}-1.x86_64.rpm", f"rog-helper-v{version}-x86_64.AppImage", f"rog-helper-{version}-linux-x86_64.tar.xz"]
        for name in names + ["rog-helper-privileged", "rog-helper-0.0.0-1.x86_64.rpm"]:
            (self.root / name).touch()
        common = shlex.quote(str(ROOT / "packaging/scripts/package-common.sh"))
        subprocess.run(["bash", "-c", f"source {common}; write_sha256sums {shlex.quote(str(self.root))}"], check=True)
        manifest = (self.root / f"rog-helper-{version}-SHA256SUMS.txt").read_text()
        for name in names:
            self.assertIn(name, manifest)
        self.assertNotIn("rog-helper-privileged", manifest)
        self.assertNotIn("0.0.0", manifest)
        subprocess.run(["sha256sum", "--check", f"rog-helper-{version}-SHA256SUMS.txt"], cwd=self.root, check=True, capture_output=True)

    def test_fedora_ci_runs_real_rpm_lifecycle_validation(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        self.assertIn("packaging/scripts/test-rpm-lifecycle.py", workflow)

    def test_ubuntu_ci_runs_real_deb_lifecycle_validation_as_root(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        self.assertIn("sudo packaging/scripts/test-deb-dpkg-lifecycle.py", workflow)
        self.assertTrue(os.access(ROOT / "packaging/scripts/test-deb-dpkg-lifecycle.py", os.X_OK))

    def test_privileged_service_has_watchdog_and_restart_rate_limits(self):
        unit = (ROOT / "packaging/systemd-system/rog-helper-privileged.service").read_text()
        self.assertIn("WatchdogSec=15s", unit)
        self.assertIn("RestartSec=5s", unit)
        self.assertIn("StartLimitIntervalSec=300s", unit)
        self.assertIn("StartLimitBurst=5", unit)

    def test_appimage_ci_smokes_built_bundle_in_isolated_session_and_display(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        self.assertIn("dbus-daemon xvfb", workflow)
        self.assertIn("packaging/scripts/test-appimage-runtime.sh", workflow)
        self.assertTrue(os.access(ROOT / "packaging/scripts/test-appimage-runtime.sh", os.X_OK))
        self.assertLess(workflow.index("Build AppImage"), workflow.index("Smoke-test AppImage runtime"))

    def test_appimage_ci_runs_packaged_payload_session_smoke(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        smoke_script = ROOT / "packaging/scripts/test-appimage-session.sh"
        session_script = (ROOT / "packaging/scripts/test-session-smoke.sh").read_text()
        self.assertTrue(smoke_script.stat().st_mode & 0o111)
        self.assertTrue((ROOT / "packaging/scripts/test-session-smoke.sh").stat().st_mode & 0o111)
        self.assertIn("packaging/scripts/test-appimage-session.sh", workflow)
        self.assertTrue(os.access(smoke_script, os.X_OK))
        self.assertIn("ROG_HELPER_SMOKE_BIN_DIR", session_script)
        self.assertIn("ROG_HELPER_SMOKE_UI_BIN", session_script)
        self.assertIn("ROG_HELPER_SMOKE_LD_LIBRARY_PATH", session_script)
        self.assertNotIn("export LD_LIBRARY_PATH=", session_script)
        self.assertNotIn("export XDG_DATA_DIRS=", session_script)
        self.assertIn('package_env+=("XDG_DATA_DIRS=$ROG_HELPER_SMOKE_XDG_DATA_DIRS")', session_script)
        self.assertIn('timeout --signal=TERM --kill-after=3s 5s env "${package_env[@]}" "$ui"', session_script)
        self.assertIn('wait "$daemon_pid" || daemon_status=$?', session_script)
        self.assertIn('[[ "$daemon_status" -eq 0 || "$daemon_status" -eq 143 ]]', session_script)


if __name__ == "__main__":
    unittest.main()
