#!/usr/bin/env python3
"""Reject unsafe control characters in bridge strings consumed by GTK."""

from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "GUI"))
from api_protocol import decode_api_response, display_engine_version


class BridgeDisplayStringSafetyTests(unittest.TestCase):
    def _decode(self, payload):
        return decode_api_response(json.dumps(payload), "", 0)

    def test_rejects_control_characters_in_device_metadata(self):
        payload = {
            "status": "connected",
            "version": "5.1.0",
            "backend": "adb",
            "serial": "device-123",
            "model": "Pixel\u0000spoofed",
            "oem": "google",
            "rom": {"name": "Android", "version": "15"},
        }
        with self.assertRaisesRegex(RuntimeError, "unsafe control characters.*model"):
            self._decode(payload)

    def test_rejects_bidirectional_override_in_device_metadata(self):
        payload = {
            "status": "connected",
            "version": "5.1.0",
            "backend": "adb",
            "serial": "device-123",
            "model": "Pixel\u202eexe",
            "oem": "google",
            "rom": {"name": "Android", "version": "15"},
        }
        with self.assertRaisesRegex(RuntimeError, "unsafe control characters.*model"):
            self._decode(payload)

    def test_accepts_rtl_text_without_directional_control_characters(self):
        payload = {
            "status": "connected",
            "version": "5.1.0",
            "backend": "adb",
            "serial": "device-123",
            "model": "هاتف بيكسل",
            "oem": "google",
            "rom": {"name": "אנדרואיד", "version": "15"},
        }
        self.assertEqual(self._decode(payload)["model"], "هاتف بيكسل")

    def test_rejects_control_characters_in_rom_metadata(self):
        payload = {
            "status": "connected",
            "version": "5.1.0",
            "backend": "adb",
            "serial": "device-123",
            "model": "Pixel",
            "oem": "google",
            "rom": {"name": "Android\nInjected line", "version": "15"},
        }
        with self.assertRaisesRegex(RuntimeError, "unsafe control characters.*rom.name"):
            self._decode(payload)

    def test_rejects_control_characters_in_package_inventory_names(self):
        package = "com.example.app\tspoofed"
        payload = {
            "status": "ok",
            "backend": "adb",
            "serial": "device-123",
            "user": 0,
            "count": 1,
            "packages": [package],
            "package_types": {"com.example.classified": "user"},
            "system_count": 0,
            "user_count": 1,
            "unclassified_count": 0,
            "classification_available": True,
        }
        with self.assertRaisesRegex(RuntimeError, "unsafe control characters.*packages"):
            self._decode(payload)

    def _package_detail(self):
        return {
            "status": "ok",
            "package": "com.example.app",
            "backend": "adb",
            "paths": ["/data/app/com.example.app/base.apk"],
            "version_name": None,
            "version_code": None,
            "requested_permissions": [],
            "components": {},
            "metadata_limited": False,
            "read_only": True,
        }

    def test_rejects_control_characters_in_apk_paths(self):
        payload = self._package_detail()
        payload["paths"] = ["/data/app/base.apk\u0000spoofed"]
        with self.assertRaisesRegex(RuntimeError, "unsafe control characters.*paths"):
            self._decode(payload)

    def test_rejects_control_characters_in_requested_permissions(self):
        payload = self._package_detail()
        payload["requested_permissions"] = ["android.permission.CAMERA\nspoofed"]
        with self.assertRaisesRegex(
            RuntimeError, "unsafe control characters.*requested_permissions"
        ):
            self._decode(payload)

    def test_rejects_control_characters_in_component_names(self):
        payload = self._package_detail()
        payload["components"] = {"activities": ["com.example.Main\rInjected"]}
        with self.assertRaisesRegex(RuntimeError, "unsafe control characters.*components"):
            self._decode(payload)

    def test_rejects_invisible_format_characters_in_apk_paths(self):
        for character in ("\u200b", "\u2060", "\ufeff", "\u00ad"):
            with self.subTest(codepoint=hex(ord(character))):
                payload = self._package_detail()
                payload["paths"] = ["/data/app/base" + character + ".apk"]
                with self.assertRaisesRegex(
                    RuntimeError, "unsafe control characters or unsafe Unicode.*paths"
                ):
                    self._decode(payload)

    def test_rejects_invisible_format_characters_in_requested_permissions(self):
        for character in ("\u200b", "\u2060", "\ufeff", "\u00ad"):
            with self.subTest(codepoint=hex(ord(character))):
                payload = self._package_detail()
                payload["requested_permissions"] = [
                    "android.permission.CAMERA" + character
                ]
                with self.assertRaisesRegex(
                    RuntimeError,
                    "unsafe control characters or unsafe Unicode.*requested_permissions",
                ):
                    self._decode(payload)

    def test_rejects_invisible_format_characters_in_component_names(self):
        for character in ("\u200b", "\u2060", "\ufeff", "\u00ad"):
            with self.subTest(codepoint=hex(ord(character))):
                payload = self._package_detail()
                payload["components"] = {
                    "activities": ["com.example.Main" + character]
                }
                with self.assertRaisesRegex(
                    RuntimeError, "unsafe control characters or unsafe Unicode.*components"
                ):
                    self._decode(payload)

    def test_rejects_unicode_line_and_paragraph_separators_in_metadata(self):
        for character in ("\u2028", "\u2029"):
            with self.subTest(codepoint=hex(ord(character))):
                payload = self._package_detail()
                payload["requested_permissions"] = [
                    "android.permission.CAMERA" + character + "spoofed"
                ]
                with self.assertRaisesRegex(
                    RuntimeError,
                    "unsafe control characters or unsafe Unicode.*requested_permissions",
                ):
                    self._decode(payload)

    def test_rejects_unicode_noncharacters_in_metadata(self):
        for character in ("\ufdd0", "\ufffe", "\uffff"):
            with self.subTest(codepoint=hex(ord(character))):
                payload = self._package_detail()
                payload["components"] = {
                    "activities": ["com.example.Main" + character]
                }
                with self.assertRaisesRegex(
                    RuntimeError,
                    "unsafe control characters or unsafe Unicode.*components",
                ):
                    self._decode(payload)

    def test_rejects_too_many_apk_paths(self):
        payload = self._package_detail()
        payload["paths"] = [f"/data/app/split-{index}.apk" for index in range(65)]
        with self.assertRaisesRegex(RuntimeError, "too many entries.*paths"):
            self._decode(payload)

    def test_accepts_maximum_number_of_apk_paths(self):
        payload = self._package_detail()
        payload["paths"] = [f"/data/app/split-{index}.apk" for index in range(64)]
        self.assertEqual(len(self._decode(payload)["paths"]), 64)

    def test_rejects_too_many_requested_permissions(self):
        payload = self._package_detail()
        payload["requested_permissions"] = [
            f"android.permission.CUSTOM_{index}" for index in range(2049)
        ]
        with self.assertRaisesRegex(
            RuntimeError, "too many entries.*requested_permissions"
        ):
            self._decode(payload)

    def test_rejects_component_count_across_categories(self):
        payload = self._package_detail()
        payload["components"] = {
            "activities": [f"com.example.Activity{index}" for index in range(2048)],
            "services": [f"com.example.Service{index}" for index in range(2049)],
        }
        with self.assertRaisesRegex(RuntimeError, "too many entries.*components"):
            self._decode(payload)

    def test_rejects_oversized_technical_metadata_entry(self):
        payload = self._package_detail()
        payload["paths"] = ["/data/app/" + "x" * (16 * 1024)]
        with self.assertRaisesRegex(RuntimeError, "oversized entry.*paths"):
            self._decode(payload)

    def test_accepts_normal_unicode_apk_paths(self):
        payload = self._package_detail()
        payload["paths"] = ["/data/app/édition/base.apk"]
        self.assertEqual(
            self._decode(payload)["paths"], ["/data/app/édition/base.apk"]
        )

    def test_sanitizes_bidi_override_in_bridge_error_message(self):
        payload = {"status": "error", "error": "Permission" + chr(0x202E) + "Denied"}
        with self.assertRaisesRegex(RuntimeError, "^Permission Denied$"):
            self._decode(payload)

    def test_sanitizes_bidi_controls_in_stderr_fallback(self):
        stderr = "Device" + chr(0x202E) + " unavailable"
        with self.assertRaisesRegex(RuntimeError, "^Device unavailable$"):
            decode_api_response("not-json", stderr, 1)

    def test_accepts_normal_unicode_device_and_package_metadata(self):
        payload = {
            "status": "connected",
            "version": "5.1.0",
            "backend": "adb",
            "serial": "device-123",
            "model": "Téléphone Édition",
            "oem": "Constructeur",
            "rom": {"name": "Android", "version": "15"},
        }
        self.assertEqual(self._decode(payload)["model"], "Téléphone Édition")


class EngineVersionDisplaySafetyTests(unittest.TestCase):
    def test_hostile_engine_versions_never_reach_the_interface(self):
        for value in (
            "<b>5.3.0</b>",
            "5.3.0<script>alert(1)</script>",
            "5.3.0\x00",
            "5.3.0\x07",
            "5.3.0\n",
            "5.3.0\u202e",
            "5.3.0\u200b",
            "5.3.0\u2066",
            "5.3.0 " + "x" * 70,
        ):
            displayed = display_engine_version({"version": value})
            self.assertEqual(displayed, "\u2014", repr(value))
            self.assertFalse(any(ord(ch) < 32 or ord(ch) in (0x202E, 0x200B, 0x2066) for ch in displayed))

    def test_valid_engine_version_is_returned_unchanged(self):
        self.assertEqual(display_engine_version({"version": "9.9.9"}), "9.9.9")


if __name__ == "__main__":
    unittest.main()
