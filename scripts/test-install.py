#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise install, update and rollback using disposable local prefixes."""

import hashlib
import importlib.util
import io
import json
from pathlib import Path
import platform
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

SCRIPT = Path(__file__).with_name("manage-install.py")
SPEC = importlib.util.spec_from_file_location("installer", SCRIPT)
INSTALLER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(INSTALLER)


class InstallTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.prefix = self.root / "install with spaces"
        self.layout = INSTALLER.Layout(self.prefix)

    def bundle(self, version, bad=None):
        members = {name: b"mock payload\n" for name in INSTALLER.PACKAGE_FILES - {"manifest.json"}}
        members[INSTALLER.APP] = f"release {version}\n".encode()
        members[INSTALLER.DESKTOP] = b"[Desktop Entry]\nName=AI Usage\nType=Application\nExec=reliquat\n"
        manifest = {
            "format": 1,
            "version": version,
            "system": platform.system(),
            "machine": "unsupported" if bad == "architecture" else platform.machine(),
            "sha256": {name: hashlib.sha256(data).hexdigest() for name, data in members.items()},
        }
        members["manifest.json"] = json.dumps(manifest).encode()
        if bad == "checksum":
            members[INSTALLER.APP] += b"modified\n"
        if bad == "path":
            members["../out-of-bundle"] = b"unexpected"
        path = self.root / f"{version}-{bad or 'normal'}.tar.gz"
        with tarfile.open(path, "w:gz") as archive:
            for name, body in members.items():
                member = tarfile.TarInfo(name)
                member.size = len(body)
                archive.addfile(member, io.BytesIO(body))
        return path

    def cli(self, *args, success=True):
        result = subprocess.run(
            [sys.executable, SCRIPT, "--prefix", self.prefix, *args],
            text=True, capture_output=True,
        )
        self.assertEqual(result.returncode == 0, success, result.stdout + result.stderr)
        return result

    def test_update_and_rollback_preserve_previous_and_unmanaged_files(self):
        old = self.bundle("0.7.2")
        new = self.bundle("0.8.0")
        self.cli("install", "--package", old)
        config = self.prefix / "config.toml"
        config.write_bytes(b"custom settings\n")
        self.assertIn(str(self.prefix / "bin"), self.layout.files[INSTALLER.DESKTOP].read_text())
        self.assertIn('Exec="', self.layout.files[INSTALLER.DESKTOP].read_text())
        self.assertTrue(self.layout.files[INSTALLER.ICON].is_file())
        self.cli("update", "--package", new, "--no-restart")
        previous = self.layout.metadata()["previous"]["folder"]
        self.assertIn("0.8.0", self.cli("status").stdout)
        self.cli("update", "--package", new, "--no-restart")
        self.assertEqual(self.layout.metadata()["previous"]["folder"], previous)
        self.cli("rollback", "--no-restart")
        self.assertEqual(self.layout.files[INSTALLER.APP].read_text(), "release 0.7.2\n")
        self.cli("rollback", "--no-restart")
        self.assertEqual(self.layout.files[INSTALLER.APP].read_text(), "release 0.8.0\n")
        self.cli("uninstall")
        self.assertFalse(any(path.exists() for path in self.layout.files.values()))
        self.assertEqual(config.read_bytes(), b"custom settings\n")

    def test_bundle_rejection_does_not_replace_installed_binary(self):
        self.cli("install", "--package", self.bundle("0.7.2"))
        binary = self.layout.files[INSTALLER.APP]
        for kind in ("checksum", "architecture", "path"):
            with self.subTest(kind=kind):
                self.cli("update", "--package", self.bundle("0.8.0", kind), success=False)
                self.assertEqual(binary.read_text(), "release 0.7.2\n")
        self.assertFalse((self.root / "out-of-bundle").exists())

    def test_legacy_rollback_keeps_manager_and_original_launcher(self):
        for name, path in self.layout.files.items():
            if name != INSTALLER.MANAGER:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"legacy\n")
                path.chmod(INSTALLER.PAYLOAD[name])
        self.cli("update", "--package", self.bundle("0.8.0"), "--no-restart")
        self.cli("rollback", "--no-restart")
        self.assertEqual(self.layout.files[INSTALLER.DESKTOP].read_bytes(), b"legacy\n")
        self.assertTrue(self.layout.files[INSTALLER.MANAGER].is_file())

    def test_failed_install_restores_files_and_metadata(self):
        self.cli("install", "--package", self.bundle("0.7.2"))
        app = self.layout.files[INSTALLER.APP]
        previous_state = self.layout.metadata()
        fresh = self.root / "new-binary"
        fresh.write_bytes(b"new")
        with self.layout.lock(), mock.patch.object(self.layout, "write_metadata", side_effect=OSError("test failure")):
            with self.assertRaises(OSError):
                INSTALLER.replace_installation(self.layout, {INSTALLER.APP: fresh}, {"version": "0.8.0"})
        self.assertEqual(app.read_text(), "release 0.7.2\n")
        self.assertTrue(self.layout.files[INSTALLER.DESKTOP].exists())
        self.assertEqual(self.layout.metadata(), previous_state)

    def test_restart_waits_for_matching_panel_before_signaling_next(self):
        dp1 = (b"COSMIC_PANEL_OUTPUT=DP-1",)
        dp2 = (b"COSMIC_PANEL_OUTPUT=DP-2",)
        samples = [{}, {30:dp1}, {30:dp1}, {30:dp1,40:dp2}]
        with mock.patch.object(INSTALLER, "panel_processes", side_effect=samples) as panel, \
             mock.patch.object(INSTALLER.signal, "pidfd_send_signal") as send:
            INSTALLER.restart_panels(self.layout.files[INSTALLER.APP], {10:dp1,20:dp2}, {10:110,20:120})
        self.assertEqual(panel.call_count, 4)
        self.assertEqual([call.args[0] for call in send.call_args_list], [110,120])


if __name__ == "__main__":
    unittest.main()
