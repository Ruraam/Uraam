#!/usr/bin/env python3
"""Regression tests for the offline debloat-profile validator."""

from __future__ import annotations

import importlib.util
import io
import json
import socket
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VALIDATOR = ROOT / "scripts" / "validate-debloat-json.py"


def load_validator():
    spec = importlib.util.spec_from_file_location("validate_debloat_json", VALIDATOR)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


class ValidatorTests(unittest.TestCase):
    def setUp(self):
        self.validator = load_validator()
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.config_dir = self.root / "Configs" / "debloat"
        self.config_dir.mkdir(parents=True)
        self.uad_file = self.root / "Configs" / "uad" / "uad_lists.json"
        self.uad_file.parent.mkdir(parents=True)
        self.manifest = self.root / "Configs" / "uad" / "source.json"
        self.catalogue = {
            "com.example.recommended": {
                "removal": "Recommended",
                "list": "Oem",
                "description": "fixture",
            },
            "com.example.reclassified": {
                "removal": "Advanced",
                "list": "Oem",
                "description": "fixture",
            },
        }
        self.uad_file.write_text(json.dumps(self.catalogue), encoding="utf-8")
        self.manifest.write_text(
            json.dumps({"source_revision": "deadbeefcafebabe"}), encoding="utf-8"
        )
        self.validator.CONFIG_DIR = self.config_dir
        self.validator.UAD_FILE = self.uad_file
        self.validator.UAD_MANIFEST = self.manifest

    def tearDown(self):
        self.tmp.cleanup()

    def write_profile(self, name, packages):
        profile = {
            "name": name,
            "description": "fixture",
            "author": "test",
            "version": "1.0",
            "apps": [{"packageName": package} for package in packages],
        }
        (self.config_dir / name).write_text(json.dumps(profile), encoding="utf-8")

    def run_validator(self, argv=None):
        stdout, stderr = io.StringIO(), io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr):
            status = self._main_with(argv or [])
        return status, stdout.getvalue(), stderr.getvalue()

    def _main_with(self, argv):
        previous = sys.argv
        sys.argv = ["validate-debloat-json.py", *argv]
        try:
            return self.validator.main()
        finally:
            sys.argv = previous

    def test_validates_bundled_catalogue_without_network(self):
        self.write_profile("Safe-Test.json", ["com.example.recommended"])
        original_socket = socket.socket

        def no_network(*args, **kwargs):
            raise AssertionError("the validator attempted network access")

        socket.socket = no_network
        try:
            status, stdout, stderr = self.run_validator()
        finally:
            socket.socket = original_socket
        self.assertEqual(status, 0, stderr)
        self.assertIn("offline", stdout)
        self.assertIn("deadbeefcafebabe", stdout)

    def test_reclassified_safe_package_fails_without_profile_change(self):
        self.write_profile("Safe-Test.json", ["com.example.reclassified"])
        status, stdout, _ = self.run_validator()
        self.assertEqual(status, 1)
        self.assertIn("expected 'Recommended'", stdout)

    def test_invalid_package_identifier_is_rejected(self):
        self.write_profile("Safe-Test.json", ["not a package id"])
        status, stdout, _ = self.run_validator()
        self.assertEqual(status, 1)
        self.assertIn("not a valid Android package ID", stdout)

    def test_safe_profile_package_absent_from_catalogue_fails(self):
        self.write_profile("Safe-Test.json", ["com.example.unknown"])
        status, stdout, _ = self.run_validator()
        self.assertEqual(status, 1)
        self.assertIn("absent from pinned UAD-NG data", stdout)

    def test_requested_profile_outside_config_dir_is_rejected(self):
        outside = self.root / "outside.json"
        outside.write_text("{}", encoding="utf-8")
        status, stdout, _ = self.run_validator([str(outside)])
        self.assertEqual(status, 1)
        self.assertIn("path is outside", stdout)

    def test_package_identifier_grammar_matches_runtime(self):
        runtime = (ROOT / "uraam.sh").read_text(encoding="utf-8")
        marker = 'select(test("'
        start = runtime.index(marker) + len(marker)
        end = runtime.index('"))', start)
        pattern = runtime[start:end].replace("\\\\", "\\")
        self.assertEqual(pattern, self.validator.PACKAGE_ID.pattern)


if __name__ == "__main__":
    unittest.main()
