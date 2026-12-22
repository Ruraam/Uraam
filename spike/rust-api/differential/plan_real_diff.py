#!/usr/bin/env python3
"""Real-device plan differential: Bash preview vs Rust plan on the S24+.

Read-only: it only runs `pm list packages`, `pm path`, `dumpsys` and `getprop`
through the ADB transport, plus a dry-run preview. No package is changed.
The device serial is never printed.

Usage: ANDROID_SERIAL=<serial> python3 plan_real_diff.py
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import plan_diff as fixtures

REPO = Path(__file__).resolve().parents[3]
PLAN = Path(
    os.environ.get(
        "URAAM_PLAN_BIN", REPO / "spike" / "rust-api" / "target" / "release" / "uraam-plan"
    )
)

# A real bundled Safe profile (one installed, protected entry on this device)
# and a real Samsung profile with selectable candidates.
CASES = [
    ("Safe-ASUS-ZenUI.json", "1"),
    ("Willie169-Samsung-Oneui8.json", "1,2"),
]


def run_bash(profile_name: str, selection: str, workspace: Path):
    repo = workspace / "repo"
    (repo / "Configs").mkdir(parents=True)
    shutil.copyfile(REPO / "uraam.sh", repo / "uraam.sh")
    shutil.copytree(REPO / "Configs" / "uad", repo / "Configs" / "uad")
    shutil.copytree(REPO / "Configs" / "debloat", repo / "Configs" / "debloat")
    profiles = sorted((repo / "Configs" / "debloat").glob("*.json"))
    index = [p.name for p in profiles].index(profile_name) + 1
    home = workspace / "home"
    home.mkdir()
    # The interactive preview shares stdin with `adb shell`, which forwards it
    # to the device. The shim keeps the scripted answers local without
    # changing the transport.
    real_adb = shutil.which("adb")
    shim = workspace / "shim"
    shim.mkdir()
    adb_shim = shim / "adb"
    adb_shim.write_text(
        f"#!/usr/bin/env bash\nexec {real_adb} \"$@\" </dev/null\n", encoding="utf-8"
    )
    adb_shim.chmod(0o755)
    driver = workspace / "preview.sh"
    driver.write_text(
        """#!/usr/bin/env bash
export URAAM_TESTING=1 NO_COLOR=1
export HOME="$HOME_DIR"
cd "$REPO_DIR" || exit 90
source ./uraam.sh
init_directories >/dev/null 2>&1
uraam_debloat
""",
        encoding="utf-8",
    )
    env = dict(os.environ)
    env.update(
        {
            "HOME_DIR": str(home),
            "REPO_DIR": str(repo),
            "PATH": f"{shim}:{env['PATH']}",
        }
    )
    stdin = f"{index}\nu\n{selection}\nd\n"
    return subprocess.run(
        ["bash", str(driver)],
        input=stdin,
        text=True,
        capture_output=True,
        env=env,
        timeout=300,
    )


def run_rust(profile_name: str, selection: str):
    profile = REPO / "Configs" / "debloat" / profile_name
    return subprocess.run(
        [
            str(PLAN),
            "--adb",
            "--profile",
            str(profile),
            "--catalogue",
            str(REPO / "Configs" / "uad" / "uad_lists.json"),
            "--selection",
            selection,
            "--action",
            "uninstall",
        ],
        text=True,
        capture_output=True,
        timeout=300,
    )


def main() -> int:
    if not os.environ.get("ANDROID_SERIAL"):
        print("ANDROID_SERIAL is required", file=sys.stderr)
        return 2
    failures = 0
    with tempfile.TemporaryDirectory(prefix="uraam-plan-real-") as tmp:
        for index, (profile, selection) in enumerate(CASES):
            workspace = Path(tmp) / str(index)
            workspace.mkdir()
            bash = run_bash(profile, selection, workspace)
            rust = run_rust(profile, selection)
            if bash.returncode != 0 or rust.returncode != 0:
                if bash.returncode != 0 and rust.returncode != 0:
                    print(f"{profile:35} both refused (bash {bash.returncode}, rust {rust.returncode})")
                else:
                    failures += 1
                    print(
                        f"{profile:35} DIVERGENCE bash rc={bash.returncode} rust rc={rust.returncode}"
                    )
                continue
            bash_plan = fixtures.parse_bash(bash.stdout)
            rust_plan = fixtures.parse_rust(json.loads(rust.stdout))
            # With no selectable entry the engine returns before asking for
            # dry-run/apply, so it prints no dry-run confirmation. The Rust
            # plan is always a dry run; normalize only that case.
            if not bash_plan["operations"] and not rust_plan["operations"]:
                bash_plan["dry_run"] = rust_plan["dry_run"] = None
            if bash_plan == rust_plan:
                print(
                    f"{profile:35} identical "
                    f"(selectable {len(rust_plan['selectable'])}, "
                    f"protected {len(rust_plan['protected'])}, "
                    f"unsafe {len(rust_plan['unsafe'])}, "
                    f"unknown {len(rust_plan['unknown'])}, "
                    f"missing {len(rust_plan['missing'])}, "
                    f"operations {len(rust_plan['operations'])})"
                )
            else:
                failures += 1
                keys = [k for k in bash_plan if bash_plan[k] != rust_plan[k]]
                print(f"{profile:35} DIVERGENCE in {keys}")
                for key in keys:
                    print(f"  bash {key}: {bash_plan[key]}")
                    print(f"  rust {key}: {rust_plan[key]}")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
