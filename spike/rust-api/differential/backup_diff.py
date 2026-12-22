#!/usr/bin/env python3
"""Differential: Bash restoration-list backup/restore vs the Rust backup engine.

Read-only for the device: everything runs through a fixture-driven mock `adb`.
Covers both compatibility directions (Rust backup read by Bash, Bash backup
read by Rust), restore dry-run classification and simulated failure parity.
The Rust binary never executes Bash or Python; this harness does, as the
oracle.
"""

from __future__ import annotations

import hashlib
import json
import os
import random
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
ENGINE_VERSION = (REPO / "uraam.sh").read_text(encoding="utf-8").split('URAAM_VERSION="', 1)[1].split('"', 1)[0]
BIN = Path(
    os.environ.get(
        "URAAM_BACKUP_BIN", REPO / "spike" / "rust-api" / "target" / "release" / "uraam-backup"
    )
)
CATALOGUE = REPO / "Configs" / "uad" / "uad_lists.json"

MOCK_ADB = r'''#!/usr/bin/env python3
import json, os, sys
fixture = json.load(open(os.environ["MOCK_FIXTURE"], encoding="utf-8"))
args = sys.argv[1:]
log = os.environ.get("MOCK_LOG")
if log:
    with open(log, "a", encoding="utf-8") as handle:
        handle.write(" ".join(args) + "\n")
def emit(text):
    sys.stdout.write(text)
if args == ["devices"]:
    emit(fixture.get("adb_devices", "List of devices attached\nTEST-SERIAL\tdevice\n"))
    sys.exit(0)
if args[:2] == ["-s", "TEST-SERIAL"]:
    rest = args[2:]
    if rest == ["get-state"]:
        emit("device\n")
        sys.exit(0)
    if rest and rest[0] == "shell":
        command = " ".join(rest[1:])
        response = fixture.get("responses", {}).get(command)
        if response is None:
            sys.exit(127)
        emit(response.get("stdout", ""))
        sys.exit(response.get("status", 0))
sys.exit(2)
'''

BASE_ALL = [
    "package:android",
    "package:com.android.systemui",
    "package:com.example.a",
    "package:com.example.absent",
    "package:com.example.active",
    "package:com.example.b",
    "package:com.example.present",
    "package:com.example.protected",
    "package:com.example.unknown",
    "package:com.example.unsafe",
]
BASE_ACTIVE = [
    "package:android",
    "package:com.android.systemui",
    "package:com.example.active",
    "package:com.example.present",
    "package:com.example.protected",
    "package:com.example.unknown",
    "package:com.example.unsafe",
]


def base_responses(all_packages=None, active=None):
    return {
        "pm list packages -u --user 0": {
            "stdout": "\n".join(all_packages or BASE_ALL) + "\n"
        },
        "pm list packages --user 0": {"stdout": "\n".join(active or BASE_ACTIVE) + "\n"},
        "pm list packages -s --user 0": {"stdout": "package:android\npackage:com.android.systemui\n"},
        "pm list packages -3 --user 0": {"stdout": "package:com.example.active\n"},
        "getprop ro.product.manufacturer": {"stdout": "Samsung\n"},
        "getprop ro.product.brand": {"stdout": "samsung\n"},
        "getprop ro.product.model": {"stdout": "SM-S926B\n"},
        "getprop ro.build.version.release": {"stdout": "16\n"},
        "getprop ro.build.version.oneui": {"stdout": "8.0\n"},
        # Code availability for the restoration-list candidates.
        "dumpsys package com.example.a": {
            "stdout": "Package [com.example.a]:\n  codePath=/system/app/A/A.apk\n"
        },
        "test -e /system/app/A/A.apk": {"status": 0},
        "dumpsys package com.example.b": {
            "stdout": "Package [com.example.b]:\n  codePath=/system/app/B/B.apk\n"
        },
        "test -e /system/app/B/B.apk": {"status": 0},
        "dumpsys package com.example.absent": {
            "stdout": "Package [com.example.absent]:\n  codePath=/system/app/Absent/Absent.apk\n"
        },
        "test -e /system/app/Absent/Absent.apk": {"status": 0},
    }


def fixture_doc(responses):
    return {
        "engine_version": ENGINE_VERSION,
        "backend": {"type": "ADB", "serial": "TEST-SERIAL", "available": True},
        "adb_devices": "List of devices attached\nTEST-SERIAL\tdevice\n",
        "responses": responses,
    }


class Workspace:
    def __init__(self, root: Path):
        self.root = root
        root.mkdir(parents=True, exist_ok=True)
        self.repo = root / "repo"
        self.repo.mkdir()
        shutil.copyfile(REPO / "uraam.sh", self.repo / "uraam.sh")
        self.mockbin = root / "mockbin"
        self.mockbin.mkdir()
        adb = self.mockbin / "adb"
        adb.write_text(MOCK_ADB, encoding="utf-8")
        adb.chmod(0o755)
        self.fixture = root / "fixture.json"
        self.log = root / "adb.log"
        self.backups = root / "backups"
        self.backups.mkdir()
        self.home = root / "home"
        self.home.mkdir()
        self.catalogue = root / "catalogue.json"
        self.catalogue.write_text(
            json.dumps(
                {
                    "com.example.a": {"removal": "Recommended"},
                    "com.example.absent": {"removal": "Recommended"},
                    "com.example.b": {"removal": "Recommended"},
                    "com.example.unsafe": {"removal": "Unsafe"},
                    "com.example.unknown": {"removal": "Bogus"},
                    "com.android.systemui": {"removal": "Recommended"},
                }
            ),
            encoding="utf-8",
        )
        # The test catalogue is pinned by its own manifest: never implicit.
        (root / "source.json").write_text(
            json.dumps(
                {
                    "source_revision": "fixture",
                    "catalogue_sha256": hashlib.sha256(
                        self.catalogue.read_bytes()
                    ).hexdigest(),
                }
            ),
            encoding="utf-8",
        )

    def write_fixture(self, responses):
        self.fixture.write_text(json.dumps(fixture_doc(responses)), encoding="utf-8")

    def env(self):
        env = dict(os.environ)
        env.update(
            {
                "PATH": f"{self.mockbin}:{env['PATH']}",
                "MOCK_FIXTURE": str(self.fixture),
                "MOCK_LOG": str(self.log),
                "ANDROID_SERIAL": "TEST-SERIAL",
                "HOME": str(self.home),
                "URAAM_TESTING": "1",
                "NO_COLOR": "1",
                "REPO_DIR": str(self.repo),
                "BACKUP_DIR": str(self.backups),
            }
        )
        return env

    def reset_log(self):
        self.log.write_text("", encoding="utf-8")

    def install_attempts(self):
        attempts = []
        for line in self.log.read_text(encoding="utf-8").splitlines():
            if "shell pm install-existing --user 0 " in line:
                attempts.append(line.rsplit(" ", 1)[-1])
        return attempts

    def bash_backup(self):
        driver = self.root / "backup_driver.sh"
        driver.write_text(
            """#!/usr/bin/env bash
cd "$REPO_DIR" || exit 90
source ./uraam.sh
detect_backend_status >/dev/null 2>&1 || true
BACKUPS_DIR="$BACKUP_DIR"
ubackup >/dev/null
ls "$BACKUPS_DIR"/*.json | head -1
""",
            encoding="utf-8",
        )
        result = subprocess.run(
            ["bash", str(driver)], env=self.env(), capture_output=True, text=True, timeout=120
        )
        assert result.returncode == 0, result.stdout + result.stderr
        return Path(result.stdout.strip().splitlines()[-1])

    def bash_load(self, backup: Path):
        driver = self.root / "load_driver.sh"
        driver.write_text(
            """#!/usr/bin/env bash
cd "$REPO_DIR" || exit 90
source ./uraam.sh
load_packages_from_json "$1" >/dev/null 2>&1 || exit 1
printf '%s\\n' "${PACKAGES[@]}"
""",
            encoding="utf-8",
        )
        result = subprocess.run(
            ["bash", str(driver), str(backup)],
            env=self.env(),
            capture_output=True,
            text=True,
            timeout=120,
        )
        assert result.returncode == 0, result.stdout + result.stderr
        return [line for line in result.stdout.splitlines() if line]

    def bash_restore(self, backup: Path):
        # One restoration list only, so menu selection is deterministic.
        for old in self.backups.glob("*.json"):
            old.unlink()
        target = self.backups / "selected.json"
        shutil.copyfile(backup, target)
        self.reset_log()
        driver = self.root / "restore_driver.sh"
        driver.write_text(
            """#!/usr/bin/env bash
cd "$REPO_DIR" || exit 90
source ./uraam.sh
pause() { :; }
start_log() { LOGFILE="$BACKUP_DIR/log.txt"; }
BACKUPS_DIR="$BACKUP_DIR"
LOGR_DIR="$BACKUP_DIR/logs"
mkdir -p "$LOGR_DIR"
uraam_restore
""",
            encoding="utf-8",
        )
        result = subprocess.run(
            ["bash", str(driver)],
            input="1\ny\n",
            env=self.env(),
            capture_output=True,
            text=True,
            timeout=180,
        )
        return result, self.install_attempts()

    def rust(self, *args):
        return subprocess.run(
            [str(BIN), *args],
            env=self.env(),
            capture_output=True,
            text=True,
            timeout=180,
        )

    def rust_create(self, output: Path, stamp: str):
        result = self.rust(
            "create",
            "--fixture",
            str(self.fixture),
            "--catalogue",
            str(self.catalogue),
            "--output",
            str(output),
            "--created-at",
            stamp,
        )
        assert result.returncode == 0, result.stdout + result.stderr
        return json.loads(result.stdout)

    def rust_plan(self, backup: Path, allow_legacy=False):
        args = [
            "plan",
            "--backup",
            str(backup),
            "--fixture",
            str(self.fixture),
            "--catalogue",
            str(self.catalogue),
        ]
        if allow_legacy:
            args.append("--allow-legacy")
        result = self.rust(*args)
        return result, (json.loads(result.stdout) if result.stdout.strip() else {})

    def rust_guarded(
        self, backup: Path, script: dict, total: int, name="guarded", fresh=True
    ):
        script_path = self.root / f"{name}-script.json"
        script_path.write_text(json.dumps(script), encoding="utf-8")
        journal = self.root / f"{name}-journal.json"
        lock = self.root / f"{name}.lock"
        if fresh:
            for stale in (journal, lock):
                stale.unlink(missing_ok=True)
        result = self.rust(
            "guarded",
            "--backup",
            str(backup),
            "--fixture",
            str(self.fixture),
            "--catalogue",
            str(self.catalogue),
            "--script",
            str(script_path),
            "--confirm",
            f"RESTORE {total}",
            "--journal",
            str(journal),
            "--lock",
            str(lock),
        )
        return result, (json.loads(result.stdout) if result.stdout.strip() else {})

    def rust_simulate(self, backup: Path, script: dict, allow_legacy=False):
        script_path = self.root / "script.json"
        script_path.write_text(json.dumps(script), encoding="utf-8")
        args = [
            "simulate",
            "--backup",
            str(backup),
            "--script",
            str(script_path),
            "--fixture",
            str(self.fixture),
            "--catalogue",
            str(self.catalogue),
        ]
        if allow_legacy:
            args.append("--allow-legacy")
        result = self.rust(*args)
        return result, (json.loads(result.stdout) if result.stdout.strip() else {})


def legacy_backup(path: Path, apps):
    path.write_text(
        json.dumps(
            {
                "name": "forged",
                "description": "forged",
                "author": "test",
                "version": "1.0",
                "device": "SM-S926B",
                "android_version": "16",
                "created_at": "20260101_000000",
                "apps": [{"packageName": app} for app in apps],
            }
        ),
        encoding="utf-8",
    )


def main() -> int:
    if not BIN.exists():
        print(f"missing Rust backup binary: {BIN}", file=sys.stderr)
        return 2
    failures = []
    with tempfile.TemporaryDirectory(prefix="uraam-backup-diff-") as tmp:
        root = Path(tmp)
        workspace = Workspace(root / "a")
        responses = base_responses()
        workspace.write_fixture(responses)

        # A. Rust backup read by Bash.
        output = root / "a" / "rust-backup.json"
        created = workspace.rust_create(output, "20260101_000000")
        loaded = workspace.bash_load(output)
        expected = ["com.example.a", "com.example.absent", "com.example.b"]
        if loaded != expected:
            failures.append(f"rust backup -> bash load: {loaded} != {expected}")
        else:
            print(f"rust backup -> bash load: {loaded}")

        # B. Bash backup read by Rust.
        bash_backup = workspace.bash_backup()
        refused, body = workspace.rust_plan(bash_backup)
        if refused.returncode != 1 or body.get("status") != "legacy_unverified":
            failures.append(f"legacy backup was not refused: rc={refused.returncode} {body}")
        else:
            print("bash backup -> rust: refused as legacy_unverified")
        allowed, body = workspace.rust_plan(bash_backup, allow_legacy=True)
        rust_packages = [entry["package"] for entry in body.get("entries", [])]
        if allowed.returncode != 0 or rust_packages != expected:
            failures.append(f"bash backup -> rust allow: {rust_packages} != {expected} (rc {allowed.returncode})")
        else:
            print(f"bash backup -> rust (allow-legacy): {rust_packages}")

        # C. Normal restore parity: Bash attempts == Rust operations.
        _, body = workspace.rust_plan(output)
        rust_operations = [operation["package"] for operation in body.get("operations", [])]
        _, attempts = workspace.bash_restore(output)
        normal_attempts = attempts
        if attempts != rust_operations:
            failures.append(f"normal restore: bash attempts {attempts} != rust operations {rust_operations}")
        else:
            print(f"normal restore parity: {attempts}")

        # D. Adversarial legacy backup: Bash attempts everything, Rust refuses.
        forged = root / "a" / "forged.json"
        legacy_backup(
            forged,
            [
                "android",
                "com.android.systemui",
                "com.example.a",
                "com.example.absent",
                "com.example.gone",
                "com.example.present",
                "com.example.unknown",
                "com.example.unsafe",
            ],
        )
        _, attempts = workspace.bash_restore(forged)
        _, body = workspace.rust_plan(forged, allow_legacy=True)
        verdicts = {entry["package"]: entry["verdict"] for entry in body.get("entries", [])}
        operations = [operation["package"] for operation in body.get("operations", [])]
        if not set(operations) <= set(attempts):
            failures.append(f"adversarial: rust operations {operations} not a subset of bash {attempts}")
        expected_verdicts = {
            "android": "SINGLE_SEGMENT",
            "com.android.systemui": "PROTECTED",
            "com.example.gone": "ABSENT_FROM_DEVICE",
            "com.example.present": "ALREADY_PRESENT",
            "com.example.unknown": "UNKNOWN",
            "com.example.unsafe": "UNSAFE",
        }
        for package, verdict in expected_verdicts.items():
            if verdicts.get(package) != verdict:
                failures.append(f"adversarial: {package} verdict {verdicts.get(package)!r} != {verdict!r}")
        print(f"adversarial bash attempts: {attempts}")
        print(f"adversarial rust operations: {operations}")
        print(f"adversarial rust verdicts: {verdicts}")

        # E. Failure parity: Bash continues, Rust continues.
        responses = base_responses()
        responses["pm install-existing --user 0 com.example.a"] = {"status": 1, "stdout": "Failure [not installed for 0]\n"}
        responses["pm install-existing --user 0 com.example.b"] = {"status": 0, "stdout": "Success\n"}
        workspace.write_fixture(responses)
        restore, attempts = workspace.bash_restore(output)
        _, report = workspace.rust_simulate(
            output,
            {
                "responses": {
                    "com.example.a": [{"result": "failure", "status": 1, "message": "Failure [not installed for 0]"}],
                    "com.example.absent": [{"result": "success"}],
                    "com.example.b": [{"result": "success"}],
                }
            },
        )
        counts = report.get("counts", {})
        if attempts != expected or counts.get("failed") != 1 or counts.get("restored") != 2:
            failures.append(f"failure parity: bash {attempts} rust {counts}")
        else:
            print(f"failure parity: bash attempted {attempts}, rust {counts}")

        # F. Timeout parity: both stop after the timed-out package.
        responses["pm install-existing --user 0 com.example.a"] = {"status": 124}
        workspace.write_fixture(responses)
        restore, attempts = workspace.bash_restore(output)
        _, report = workspace.rust_simulate(
            output,
            {
                "responses": {
                    "com.example.a": [{"result": "timeout"}],
                    "com.example.absent": [{"result": "success"}],
                    "com.example.b": [{"result": "success"}],
                }
            },
        )
        counts = report.get("counts", {})
        if attempts != ["com.example.a"] or counts.get("skipped") != 2 or report.get("stopped") != "TIMEOUT":
            failures.append(f"timeout parity: bash {attempts} rust {counts} stopped={report.get('stopped')}")
        else:
            print(f"timeout parity: bash attempted {attempts}, rust {counts}, stopped TIMEOUT")

        # G. Guarded restore through the real binary: same attempts as Bash,
        # durable journal, and a timeout leaves a blocking uncertain journal.
        fixture_document = json.loads(workspace.fixture.read_text(encoding="utf-8"))
        # The guarded read refreshes all three inventories; the earlier cases
        # never needed the disabled one.
        fixture_document.setdefault("responses", {})[
            "pm list packages -d --user 0"
        ] = {"stdout": ""}
        workspace.fixture.write_text(json.dumps(fixture_document), encoding="utf-8")

        def listed(key):
            stdout = (
                fixture_document.get("responses", {}).get(key, {}).get("stdout", "")
            )
            return [
                line.removeprefix("package:")
                for line in stdout.splitlines()
                if line.startswith("package:")
            ]

        initial = {
            "all": listed("pm list packages -u --user 0"),
            "active": listed("pm list packages --user 0"),
            "disabled": listed("pm list packages -d --user 0"),
        }
        success_script = {
            "initial": initial,
            "responses": {package: [{"result": "success"}] for package in rust_operations},
        }
        guarded, guarded_report = workspace.rust_guarded(
            output, success_script, len(rust_operations)
        )
        guarded_attempts = [
            entry["package"]
            for entry in guarded_report.get("entries", [])
            if entry.get("state") == "RESTORED"
        ]
        if (
            guarded.returncode != 0
            or guarded_attempts != normal_attempts
            or guarded_report.get("journal_final") != "cleared"
        ):
            failures.append(
                f"guarded restore: bash {normal_attempts} rust {guarded_attempts} "
                f"journal {guarded_report.get('journal_final')} rc {guarded.returncode}"
            )
        else:
            print(
                f"guarded restore parity: bash {normal_attempts} rust {guarded_attempts} "
                "journal cleared"
            )

        timeout_script = {
            "initial": initial,
            "responses": {rust_operations[0]: [{"result": "timeout"}]},
        }
        _, timeout_report = workspace.rust_guarded(
            output, timeout_script, len(rust_operations), name="guarded-timeout"
        )
        blocked, blocked_report = workspace.rust_guarded(
            output, success_script, len(rust_operations), name="guarded-timeout", fresh=False
        )
        if (
            timeout_report.get("stopped") != "TIMEOUT"
            or timeout_report.get("journal_final") != "uncertain"
            or blocked.returncode != 5
        ):
            failures.append(
                f"guarded timeout: stopped {timeout_report.get('stopped')} "
                f"journal {timeout_report.get('journal_final')} "
                f"restart rc {blocked.returncode} {blocked_report.get('error')}"
            )
        else:
            print("guarded timeout: uncertain journal blocks the restart")

        # H. Missing APK code: Rust refuses with a distinct verdict. Bash, on
        # main, still attempts it; the companion Bash PR fixes that side, so
        # the divergence is named here instead of hidden.
        responses = base_responses()
        responses["test -e /system/app/Absent/Absent.apk"] = {"status": 1}
        workspace.write_fixture(responses)
        _, attempts = workspace.bash_restore(output)
        _, body = workspace.rust_plan(output)
        verdicts = {
            entry["package"]: entry["verdict"] for entry in body.get("entries", [])
        }
        operations = [
            operation["package"] for operation in body.get("operations", [])
        ]
        if (
            "com.example.absent" in operations
            or verdicts.get("com.example.absent") != "APK_MISSING"
        ):
            failures.append(
                f"missing APK: rust operations {operations} verdicts {verdicts}"
            )
        elif "com.example.absent" in attempts:
            # This branch's uraam.sh predates the Bash fix (merged in main):
            # the divergence is named, never hidden.
            print(
                "missing APK: rust refuses com.example.absent (APK_MISSING), "
                f"bash still attempts {attempts} [named divergence: old Bash copy]"
            )
        elif attempts != operations:
            failures.append(
                f"missing APK: bash attempts {attempts} != rust operations {operations}"
            )
        else:
            print(
                "missing APK: both engines refuse com.example.absent "
                f"(APK_MISSING), bash attempts {attempts}"
            )

    print("== backup/restore differential ==")
    print(f"failures: {len(failures)}")
    for failure in failures:
        print(f"  - {failure}")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
