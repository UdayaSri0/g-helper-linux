#!/usr/bin/env python3
"""Regression tests for narrow, expiring Cargo advisory exceptions."""

import importlib.util
import json
import tempfile
import tomllib
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("run_cargo_audit", Path(__file__).with_name("run-cargo-audit.py"))
AUDIT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(AUDIT)


class ExceptionPolicyTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.lock = self.root / "Cargo.lock"
        self.lock.write_text('version = 3\n\n[[package]]\nname = "example"\nversion = "1.2.3"\n', encoding="utf-8")
        self.policy = self.root / "policy.json"
        self.exception = {
            "id": "RUSTSEC-2026-0001", "package": "example", "version": "1.2.3",
            "issue": "#1", "owner": "maintainer", "reason": "test reason",
            "remediation": "upgrade example", "expires": "2099-01-01",
        }

    def tearDown(self):
        self.temp.cleanup()

    def save(self, entries):
        self.policy.write_text(json.dumps({"exceptions": entries}), encoding="utf-8")

    def test_accepts_exact_live_exception(self):
        self.save([self.exception])
        self.assertEqual(set(AUDIT.load_exceptions(self.policy, self.lock)), {("RUSTSEC-2026-0001", "example", "1.2.3")})

    def test_rejects_expired_or_unlocked_exception(self):
        self.exception["expires"] = "2000-01-01"
        self.save([self.exception])
        with self.assertRaises(ValueError):
            AUDIT.load_exceptions(self.policy, self.lock)
        self.exception["expires"] = "2099-01-01"
        self.exception["version"] = "9.9.9"
        self.save([self.exception])
        with self.assertRaises(ValueError):
            AUDIT.load_exceptions(self.policy, self.lock)

    def test_rejects_duplicate_exception(self):
        self.save([self.exception, self.exception])
        with self.assertRaises(ValueError):
            AUDIT.load_exceptions(self.policy, self.lock)

    def test_exception_must_match_advisory_package_and_version(self):
        exact = {("RUSTSEC-2026-0001", "example", "1.2.3"): self.exception}
        unexpected, stale = AUDIT.compare_findings({("RUSTSEC-2026-0001", "example", "9.9.9")}, exact)
        self.assertEqual(unexpected, {("RUSTSEC-2026-0001", "example", "9.9.9")})
        self.assertEqual(stale, {("RUSTSEC-2026-0001", "example", "1.2.3")})

    def test_incomplete_yanked_metadata_is_a_critical_audit_error(self):
        stderr = "error: couldn't check if the package is yanked: not found: No such crate in crates.io index: example"
        self.assertEqual(AUDIT.incomplete_audit_errors(stderr), [stderr])
        self.assertEqual(AUDIT.incomplete_audit_errors(""), [])
        self.assertTrue(AUDIT.audit_failed(set(), set(), {("RUSTSEC-2020-0071", "time", "0.2.22")}, {}, 0, stderr))

    def test_unsound_and_yanked_findings_fail_closed(self):
        for category in ("unsound", "yanked"):
            with self.subTest(category=category):
                self.assertTrue(AUDIT.audit_failed(set(), set(), set(), {category: [object()]}, 0, ""))
        self.assertFalse(AUDIT.audit_failed(set(), set(), set(), {"unmaintained": [object()]}, 0, ""))

    def test_real_finding_and_exception_state_are_checked(self):
        finding = ("RUSTSEC-2020-0071", "time", "0.2.22")
        self.assertTrue(AUDIT.audit_failed({finding}, set(), {finding}, {}, 1, ""))
        self.assertTrue(AUDIT.audit_failed(set(), {finding}, {finding}, {}, 1, ""))
        self.assertFalse(AUDIT.audit_failed(set(), set(), {finding}, {}, 1, ""))

    def test_audit_uses_workspace_lockfile_and_keeps_yanked_and_unsound_denials(self):
        command = AUDIT.audit_command(Path("Cargo.lock"), Path("/tmp/advisory-db"))
        self.assertIn("Cargo.lock", command)
        self.assertEqual(command.count("--deny"), 2)
        self.assertIn("unsound", command)
        self.assertIn("yanked", command)

    def test_workspace_lockfile_uses_patched_rustix_and_fixture_stays_vulnerable(self):
        root = Path(__file__).resolve().parents[1]
        locked = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))["package"]
        rustix = [package["version"] for package in locked if package["name"] == "rustix"]
        self.assertIn("1.1.6", rustix)
        fixture = tomllib.loads((root / ".github/security-fixtures/RUSTSEC-2020-0071/Cargo.lock").read_text(encoding="utf-8"))["package"]
        self.assertIn(("time", "0.2.22"), {(package["name"], package["version"]) for package in fixture})


class AuditMainTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        (self.root / "Cargo.lock").write_text('version = 3\n\n[[package]]\nname = \"example\"\nversion = \"1.0.0\"\n', encoding="utf-8")
        (self.root / "policy.json").write_text('{"exceptions": []}', encoding="utf-8")
        self.db = self.root / "db"
        self.db.mkdir()
        self.summary = self.root / "summary.md"

    def tearDown(self):
        self.temp.cleanup()

    def report(self, warnings=None, vulnerabilities=None):
        return {"warnings": warnings or {}, "vulnerabilities": vulnerabilities or {"found": False, "count": 0, "list": []}}

    def run_main(self, report, returncode=0, stderr=""):
        from unittest.mock import patch
        from types import SimpleNamespace
        stdout = report if isinstance(report, str) else json.dumps(report)
        result = SimpleNamespace(stdout=stdout, stderr=stderr, returncode=returncode)
        with patch.object(AUDIT.sys, "argv", ["run-cargo-audit.py", "--file", str(self.root / "Cargo.lock"), "--policy", str(self.root / "policy.json"), "--db", str(self.db)]), \
             patch.dict(AUDIT.os.environ, {"GITHUB_STEP_SUMMARY": str(self.summary)}), \
             patch.object(AUDIT.subprocess, "check_output", side_effect=["db-revision\n", "cargo-audit-audit 0.22.2\n"]), \
             patch.object(AUDIT.subprocess, "run", return_value=result):
            return AUDIT.main()

    def test_main_reports_advisory_and_null_advisory_warnings_in_console_and_summary(self):
        report = self.report({
            "unmaintained": [{"advisory": {"id": "RUSTSEC-2026-0001", "title": "No longer maintained"}, "package": {"name": "old-crate", "version": "1.0.0"}}],
            "yanked": [{"advisory": None, "package": {"name": "pin-project-lite", "version": "0.2.16"}, "message": "crate is yanked"}],
        })
        from contextlib import redirect_stdout
        import io
        output = io.StringIO()
        with redirect_stdout(output):
            self.assertEqual(self.run_main(report), 1)
        console = output.getvalue()
        summary = self.summary.read_text(encoding="utf-8")
        for text in ("RUSTSEC-2026-0001", "No longer maintained", "pin-project-lite 0.2.16", "crate is yanked"):
            self.assertIn(text, console)
        for text in ("RUSTSEC-2026-0001", "No longer maintained", "`pin-project-lite` 0.2.16", "crate is yanked"):
            self.assertIn(text, summary)

    def test_main_denies_unsound_and_yanked_warnings(self):
        for category in ("unsound", "yanked"):
            with self.subTest(category=category):
                self.summary.unlink(missing_ok=True)
                report = self.report({category: [{"advisory": None, "package": {"name": "bad", "version": "1.0"}}]})
                self.assertEqual(self.run_main(report), 1)

    def test_main_accepts_clean_report(self):
        self.assertEqual(self.run_main(self.report()), 0)

    def test_main_rejects_malformed_json_and_null_vulnerabilities(self):
        for report in ("{broken", {"warnings": {}, "vulnerabilities": None}):
            with self.subTest(report=report):
                self.assertEqual(self.run_main(report), 1)

    def test_main_rejects_scanner_error_even_when_exception_matches_finding(self):
        (self.root / "policy.json").write_text(json.dumps({"exceptions": [{
            "id": "RUSTSEC-2026-0001", "package": "example", "version": "1.0.0",
            "issue": "#1", "owner": "maintainer", "reason": "approved for test",
            "remediation": "upgrade example", "expires": "2099-01-01",
        }]}), encoding="utf-8")
        report = self.report(vulnerabilities={"found": True, "count": 1, "list": [{
            "advisory": {"id": "RUSTSEC-2026-0001"}, "package": {"name": "example", "version": "1.0.0"},
        }]})
        from unittest.mock import patch
        from types import SimpleNamespace
        with patch.object(AUDIT.sys, "argv", ["run-cargo-audit.py", "--file", str(self.root / "Cargo.lock"), "--policy", str(self.root / "policy.json"), "--db", str(self.db)]), \
             patch.dict(AUDIT.os.environ, {"GITHUB_STEP_SUMMARY": str(self.summary)}), \
             patch.object(AUDIT.subprocess, "check_output", side_effect=["db-revision", "cargo-audit-audit 0.22.2"]), \
             patch.object(AUDIT.subprocess, "run", return_value=SimpleNamespace(stdout=json.dumps(report), stderr="scanner internal error", returncode=2)):
            self.assertEqual(AUDIT.main(), 1)

    def test_main_rejects_scanner_error_even_with_valid_json(self):
        report = self.report()
        from unittest.mock import patch
        from types import SimpleNamespace
        with patch.object(AUDIT.sys, "argv", ["run-cargo-audit.py", "--file", str(self.root / "Cargo.lock"), "--policy", str(self.root / "policy.json"), "--db", str(self.db)]), \
             patch.dict(AUDIT.os.environ, {"GITHUB_STEP_SUMMARY": str(self.summary)}), \
             patch.object(AUDIT.subprocess, "check_output", side_effect=["db-revision", "cargo-audit-audit 0.22.2"]), \
             patch.object(AUDIT.subprocess, "run", return_value=SimpleNamespace(stdout=json.dumps(report), stderr="scanner internal error", returncode=2)):
            self.assertEqual(AUDIT.main(), 1)


class AuditReportValidationTests(unittest.TestCase):
    def test_rejects_malformed_findings_and_warnings(self):
        cases = (
            {},
            {"warnings": {}, "vulnerabilities": {"found": False, "count": 1, "list": [{"advisory": None, "package": {}}]}},
            {"warnings": {}, "vulnerabilities": {"found": False, "list": []}},
            {"warnings": {}, "vulnerabilities": {"found": False, "count": "0", "list": []}},
            {"warnings": {"yanked": {"bad": True}}, "vulnerabilities": {"found": False, "count": 0, "list": []}},
            {"warnings": {"YANKED": [{"package": {"name": "bad", "version": "1"}}]}, "vulnerabilities": {"found": False, "count": 0, "list": []}},
            {"warnings": {"yanked": [{"package": {"name": "bad", "version": "1"}}]}, "vulnerabilities": {"found": False, "count": 0, "list": []}},
            {"warnings": {"yanked": [{"advisory": None, "package": {"version": "1"}}]}, "vulnerabilities": {"list": []}},
            {"warnings": {}, "vulnerabilities": {"count": 2, "list": []}},
        )
        for report in cases:
            with self.subTest(report=report), self.assertRaises(ValueError):
                AUDIT.validate_report(report)

    def test_rejects_incomplete_scanner_result(self):
        from unittest.mock import patch
        from types import SimpleNamespace
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "Cargo.lock").write_text('version = 3\n\n[[package]]\nname = \"example\"\nversion = \"1.0.0\"\n', encoding="utf-8")
            (root / "policy.json").write_text('{"exceptions": []}', encoding="utf-8")
            db = root / "db"
            db.mkdir()
            with patch.object(AUDIT.sys, "argv", ["run-cargo-audit.py", "--file", str(root / "Cargo.lock"), "--policy", str(root / "policy.json"), "--db", str(db)]), \
                 patch.object(AUDIT.subprocess, "check_output", side_effect=["db-revision", "cargo-audit-audit 0.22.2"]), \
                 patch.object(AUDIT.subprocess, "run", return_value=SimpleNamespace(stdout="", stderr="scanner exploded", returncode=2)):
                self.assertEqual(AUDIT.main(), 1)


if __name__ == "__main__":
    unittest.main()
