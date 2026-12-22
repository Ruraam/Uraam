#!/usr/bin/env python3
"""Differential: Bash apply (mocked device) vs Rust simulated apply.

The Bash oracle runs the real `uraam_debloat` preview + apply against a mock
`adb`; the Rust side runs the same plan and a scripted apply transport. Device
commands are logged, never executed. Compares the attempted package sequence,
per-package outcome and the final journal state.
"""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
ENGINE_VERSION = (REPO / "uraam.sh").read_text(encoding="utf-8").split('URAAM_VERSION="', 1)[1].split('"', 1)[0]
TARGET = REPO / "spike" / "rust-api" / "target" / "release"
PLAN = TARGET / "uraam-plan"
BACKUP = TARGET / "uraam-backup"
APPLY = TARGET / "uraam-apply"
sys.path.insert(0, str(Path(__file__).resolve().parent))
import api_diff as api  # noqa: E402

CATALOGUE = {
    "com.example.a": {"removal": "Recommended", "list": "Oem"},
    "com.example.b": {"removal": "Recommended", "list": "Oem"},
    "com.example.inactive": {"removal": "Recommended", "list": "Oem"},
}

BASE_RESPONSES = {
    "getprop ro.product.manufacturer": {"stdout": "Samsung\n"},
    "getprop ro.product.brand": {"stdout": "samsung\n"},
    "getprop ro.product.model": {"stdout": "SM-S926B\n"},
    "getprop ro.build.version.release": {"stdout": "16\n"},
    "getprop ro.build.version.oneui": {"stdout": "8.0\n"},
    "pm list packages --user 0": {
        "stdout": "package:com.example.a\npackage:com.example.b\n"
    },
    "pm list packages -u --user 0": {
        "stdout": "package:com.example.a\npackage:com.example.b\npackage:com.example.inactive\n"
    },
    "pm list packages -s --user 0": {"stdout": "package:com.example.a\n"},
    "pm list packages -3 --user 0": {"stdout": "package:com.example.b\n"},
    "pm list packages -d --user 0": {"stdout": ""},
    # Reversibility reads: the code exists on a read-only partition.
    "pm path --user 0 com.example.a": {"stdout": "package:/system/app/A/A.apk\n"},
    "pm path --user 0 com.example.b": {"stdout": "package:/system/app/B/B.apk\n"},
    "test -e /system/app/A/A.apk": {"status": 0},
    "test -e /system/app/B/B.apk": {"status": 0},
}


class Case:
    def __init__(self, name, apply_responses, confirmation="APPLY 2", conditional=False):
        self.name = name
        self.conditional = conditional
        self.apply_responses = apply_responses
        self.confirmation = confirmation


CASES = [
    Case("success", {"com.example.a": [{"result": "success"}], "com.example.b": [{"result": "success"}]}),
    Case("failure on first", {"com.example.a": [{"result": "failure", "status": 1, "message": "Failure [not installed for 0]"}]}),
    Case("timeout on first", {"com.example.a": [{"result": "timeout"}]}),
    Case("wrong confirmation", {"com.example.a": [{"result": "success"}], "com.example.b": [{"result": "success"}]}, confirmation="APPLY 1"),
    Case("garbage confirmation", {"com.example.a": [{"result": "success"}], "com.example.b": [{"result": "success"}]}, confirmation="nope"),
    # The Rust engine refuses a conditional verdict by default; Bash has no
    # such policy yet. Named divergence, checked explicitly in main().
    Case("conditional refused", {"com.example.a": [{"result": "success"}], "com.example.b": [{"result": "success"}]}, conditional=True),
]


def bash_response(response):
    """Translate a Rust apply-script response into mock device output."""
    result = response.get("result")
    if result == "success":
        return {"status": 0, "stdout": "Success\n"}
    if result == "failure":
        return {
            "status": response.get("status", 1),
            "stdout": response.get("message", ""),
        }
    if result == "timeout":
        return {"status": 124}
    if result == "disconnected":
        return {"status": 1}
    if result == "truncated":
        return {"status": 0, "stdout": "partial"}
    raise ValueError(response)


def conditional_responses():
    """The same packages, but their APK lives on a writable partition."""
    responses = dict(BASE_RESPONSES)
    responses["pm path --user 0 com.example.a"] = {"stdout": "package:/data/app/A/base.apk\n"}
    responses["pm path --user 0 com.example.b"] = {"stdout": "package:/data/app/B/base.apk\n"}
    responses["test -e /data/app/A/base.apk"] = {"status": 0}
    responses["test -e /data/app/B/base.apk"] = {"status": 0}
    return responses


def write_repo(workspace: Path):
    repo = workspace / "repo"
    (repo / "Configs" / "uad").mkdir(parents=True)
    (repo / "Configs" / "debloat").mkdir(parents=True)
    shutil.copyfile(REPO / "uraam.sh", repo / "uraam.sh")
    catalogue_text = json.dumps(CATALOGUE)
    (repo / "Configs" / "uad" / "uad_lists.json").write_text(catalogue_text, encoding="utf-8")
    (repo / "Configs" / "uad" / "source.json").write_text(
        json.dumps(
            {
                "source_revision": "fixture",
                "catalogue_sha256": hashlib.sha256(catalogue_text.encode()).hexdigest(),
            }
        ),
        encoding="utf-8",
    )
    (repo / "Configs" / "debloat" / "Test.json").write_text(
        json.dumps(
            {
                "name": "fixture",
                "description": "fixture",
                "author": "test",
                "version": "1.0",
                "apps": [
                    {"packageName": "com.example.a"},
                    {"packageName": "com.example.b"},
                ],
            }
        ),
        encoding="utf-8",
    )
    return repo


def run_bash(case: Case, workspace: Path, repo: Path):
    mockbin = workspace / "mockbin"
    api.write_mockbin(mockbin, "ADB")
    log = workspace / "adb.log"
    log.write_text("", encoding="utf-8")
    fixture = {
        "engine_version": ENGINE_VERSION,
        "backend": {"type": "ADB", "serial": "TEST-SERIAL", "available": True},
        "adb_devices": "List of devices attached\nTEST-SERIAL\tdevice\n",
        "responses": dict(
            conditional_responses() if case.conditional else BASE_RESPONSES
        ),
    }
    for package, responses in case.apply_responses.items():
        fixture["responses"][f"pm uninstall -k --user 0 {package}"] = bash_response(
            responses[0]
        )
    fixture_path = workspace / "fixture.json"
    fixture_path.write_text(json.dumps(fixture), encoding="utf-8")

    home = workspace / "home"
    home.mkdir()
    driver = workspace / "apply_driver.sh"
    driver.write_text(
        """#!/usr/bin/env bash
export URAAM_TESTING=1 NO_COLOR=1
export PATH="$MOCKBIN:$PATH"
export ANDROID_SERIAL=TEST-SERIAL
export MOCK_FIXTURE="$FIXTURE"
export MOCK_LOG="$LOG"
export HOME="$HOME_DIR"
cd "$REPO_DIR" || exit 90
source ./uraam.sh
pause() { :; }
init_directories >/dev/null 2>&1
uraam_debloat
""",
        encoding="utf-8",
    )
    env = dict(os.environ)
    env.update(
        {
            "MOCKBIN": str(mockbin),
            "FIXTURE": str(fixture_path),
            "LOG": str(log),
            "HOME_DIR": str(home),
            "REPO_DIR": str(repo),
        }
    )
    stdin = f"1\nu\n1,2\na\n{case.confirmation}\n"
    result = subprocess.run(
        ["bash", str(driver)],
        input=stdin,
        text=True,
        capture_output=True,
        env=env,
        timeout=180,
    )
    attempts = []
    for line in log.read_text(encoding="utf-8").splitlines():
        if "shell pm uninstall -k --user 0 " in line:
            attempts.append(line.rsplit(" ", 1)[-1])
    journal = repo / "Logs" / "debloat" / "active-operation.json"
    return result, attempts, journal_state(journal)


def journal_state(path: Path):
    if not path.exists():
        return "clear"
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return "uncertain"
    state = value.get("state")
    if state == "cleared":
        return "clear"
    return "uncertain"


def run_rust(case: Case, workspace: Path, repo: Path):
    fixture_path = workspace / "fixture.json"
    if case.conditional:
        document = json.loads(fixture_path.read_text(encoding="utf-8"))
        document["responses"] = conditional_responses()
        fixture_path.write_text(json.dumps(document), encoding="utf-8")
    profile = repo / "Configs" / "debloat" / "Test.json"
    catalogue = repo / "Configs" / "uad" / "uad_lists.json"
    plan_path = workspace / "plan.json"
    backup_path = workspace / "backup.json"
    script_path = workspace / "apply-script.json"
    journal = workspace / "journal.json"
    lock = workspace / "apply.lock"
    env = dict(os.environ)
    env.update({"PATH": f"{workspace / 'mockbin'}:{env['PATH']}"})

    plan = subprocess.run(
        [
            str(PLAN), "--profile", str(profile), "--catalogue", str(catalogue),
            "--fixture", str(fixture_path), "--selection", "1,2", "--action", "uninstall",
        ],
        capture_output=True, text=True, env=env, timeout=120,
    )
    assert plan.returncode == 0, plan.stdout + plan.stderr
    plan_path.write_text(plan.stdout, encoding="utf-8")

    backup = subprocess.run(
        [
            str(BACKUP), "create", "--fixture", str(fixture_path), "--catalogue", str(catalogue),
            "--output", str(backup_path), "--created-at", "20260101_000000",
        ],
        capture_output=True, text=True, env=env, timeout=120,
    )
    assert backup.returncode == 0, backup.stdout + backup.stderr

    script_path.write_text(
        json.dumps(
            {
                "initial_active": ["com.example.a", "com.example.b"],
                "responses": case.apply_responses,
            }
        ),
        encoding="utf-8",
    )
    apply_result = subprocess.run(
        [
            str(APPLY), "--plan", str(plan_path), "--backup", str(backup_path),
            "--catalogue", str(catalogue), "--fixture", str(fixture_path),
            "--script", str(script_path), "--confirm", case.confirmation,
            "--journal", str(journal), "--lock", str(lock),
        ],
        capture_output=True, text=True, env=env, timeout=120,
    )
    try:
        report = json.loads(apply_result.stdout)
    except json.JSONDecodeError:
        report = {}
    attempts = [
        entry["package"]
        for entry in report.get("entries", [])
        if entry.get("state") in ("APPLIED", "UNCERTAIN")
    ]
    return apply_result, attempts, report.get("journal_final", "missing"), report


def main() -> int:
    for binary in (PLAN, BACKUP, APPLY):
        if not binary.exists():
            print(f"missing Rust binary: {binary}", file=sys.stderr)
            return 2
    failures = 0
    with tempfile.TemporaryDirectory(prefix="uraam-apply-diff-") as tmp:
        for index, case in enumerate(CASES):
            workspace = Path(tmp) / str(index)
            workspace.mkdir()
            repo = write_repo(workspace)
            bash, bash_attempts, bash_journal = run_bash(case, workspace, repo)
            rust, rust_attempts, rust_journal, report = run_rust(case, workspace, repo)
            bash_journal = "clear" if bash_journal == "clear" else "uncertain"
            rust_journal = "clear" if rust_journal in ("cleared", "absent") else "uncertain"
            if case.conditional:
                if rust.returncode != 5 or rust_attempts != []:
                    failures += 1
                    print(f"{case.name:24} UNEXPECTED: rust {rust_attempts} "
                          f"rc={rust.returncode} {json.dumps(report)[:300]}")
                elif bash_attempts == []:
                    print(f"{case.name:24} identical (both refuse: conditional policy)")
                elif bash_attempts == ["com.example.a", "com.example.b"]:
                    print(
                        f"{case.name:24} named divergence: bash attempts {bash_attempts}, "
                        "rust refuses (Bash copy without the policy)"
                    )
                else:
                    failures += 1
                    print(f"{case.name:24} UNEXPECTED: bash {bash_attempts} rust {rust_attempts}")
                continue
            problems = []
            if bash.returncode != 0 or rust.returncode != 0:
                problems.append(f"rc bash={bash.returncode} rust={rust.returncode}")
            if bash_attempts != rust_attempts:
                problems.append(f"attempts bash={bash_attempts} rust={rust_attempts}")
            if bash_journal != rust_journal:
                problems.append(f"journal bash={bash_journal} rust={rust_journal}")
            if problems:
                failures += 1
                print(f"{case.name:24} DIVERGENCE: {'; '.join(problems)}")
                print(f"  rust report: {json.dumps(report)[:400]}")
                print(f"  bash tail: {bash.stdout[-300:]!r}")
            else:
                print(
                    f"{case.name:24} identical (attempts {rust_attempts}, journal {rust_journal})"
                )
    print("== apply differential ==")
    print(f"cases: {len(CASES)}, failures: {failures}")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
