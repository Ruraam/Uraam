#!/usr/bin/env python3
"""Differential test: Bash debloat preview/dry-run vs Rust plan.

For each case a throwaway URAAM checkout is created with one profile and a
fixture-driven mock `adb`. The real `uraam.sh` is sourced and `uraam_debloat`
is driven with scripted stdin (profile number, action, selection, dry-run).
The Rust plan binary consumes the same profile, catalogue, inventory and
selection. The two plans are compared group by group, package by package, in
order.

This harness may run Bash and Python because it is the differential harness.
The Rust binaries never invoke either.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
ENGINE_VERSION = (REPO / "uraam.sh").read_text(encoding="utf-8").split('URAAM_VERSION="', 1)[1].split('"', 1)[0]
PLAN = Path(
    os.environ.get(
        "URAAM_PLAN_BIN", REPO / "spike" / "rust-api" / "target" / "release" / "uraam-plan"
    )
)
sys.path.insert(0, str(Path(__file__).resolve().parent))
import api_diff as api  # noqa: E402

PROFILE_TEMPLATE = {
    "name": "differential fixture",
    "description": "fixture",
    "author": "test",
    "version": "1.0",
}

# Small catalogue with one entry per risk class, so the fixture cases exercise
# every plan group without depending on the bundled UAD data. The real device
# differential uses the bundled catalogue.
SYNTHETIC_CATALOGUE = {
    "com.example.rec": {"removal": "Recommended", "list": "Oem"},
    "com.example.adv": {"removal": "Advanced", "list": "Oem"},
    "com.example.unsafe": {"removal": "Unsafe", "list": "Oem"},
    "com.example.weird": {"removal": "Bogus", "list": "Oem"},
}


class Case:
    def __init__(self, name, packages, responses=None, selection="1", catalogue=None):
        self.name = name
        self.packages = packages
        self.catalogue = catalogue or SYNTHETIC_CATALOGUE
        self.responses = dict(api.BASE_RESPONSES)
        if responses:
            self.responses.update(responses)
        self.selection = selection


def write_profile(path: Path, packages):
    data = dict(PROFILE_TEMPLATE)
    data["apps"] = [{"packageName": package} for package in packages]
    path.write_text(json.dumps(data), encoding="utf-8")


def run_case(case: Case, workspace: Path):
    repo = workspace / "repo"
    (repo / "Configs" / "uad").mkdir(parents=True)
    (repo / "Configs" / "debloat").mkdir(parents=True)
    shutil.copyfile(REPO / "uraam.sh", repo / "uraam.sh")
    catalogue_text = json.dumps(case.catalogue)
    (repo / "Configs" / "uad" / "uad_lists.json").write_text(catalogue_text, encoding="utf-8")
    # Keep the real revision name but pin the synthetic catalogue's own hash.
    manifest = json.loads((REPO / "Configs" / "uad" / "source.json").read_text(encoding="utf-8"))
    manifest["catalogue_sha256"] = hashlib.sha256(catalogue_text.encode()).hexdigest()
    (repo / "Configs" / "uad" / "source.json").write_text(
        json.dumps(manifest), encoding="utf-8"
    )
    profile = repo / "Configs" / "debloat" / "Test.json"
    write_profile(profile, case.packages)

    fixture = {
        "engine_version": ENGINE_VERSION,
        "backend": {"type": "ADB", "serial": "TEST-SERIAL", "available": True},
        "adb_devices": "List of devices attached\nTEST-SERIAL\tdevice\n",
        "responses": case.responses,
    }
    fixture_path = workspace / "fixture.json"
    fixture_path.write_text(json.dumps(fixture), encoding="utf-8")
    mockbin = workspace / "mockbin"
    api.write_mockbin(mockbin, "ADB")

    home = workspace / "home"
    home.mkdir()
    driver = workspace / "preview.sh"
    driver.write_text(
        """#!/usr/bin/env bash
export URAAM_TESTING=1 NO_COLOR=1
export PATH="$MOCKBIN:$PATH"
export ANDROID_SERIAL=TEST-SERIAL
export MOCK_FIXTURE="$FIXTURE"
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
            "MOCKBIN": str(mockbin),
            "FIXTURE": str(fixture_path),
            "HOME_DIR": str(home),
            "REPO_DIR": str(repo),
        }
    )
    stdin = f"1\nu\n{case.selection}\nd\n"
    bash = subprocess.run(
        ["bash", str(driver)],
        input=stdin,
        text=True,
        capture_output=True,
        env=env,
        timeout=120,
    )
    rust = subprocess.run(
        [
            str(PLAN),
            "--profile",
            str(profile),
            "--catalogue",
            str(repo / "Configs" / "uad" / "uad_lists.json"),
            "--fixture",
            str(fixture_path),
            "--selection",
            case.selection,
            "--action",
            "uninstall",
        ],
        text=True,
        capture_output=True,
        timeout=120,
    )
    return bash, rust


CANDIDATE = re.compile(r"^  \[(\d+)\] \[(Recommended|Advanced|Expert)\] \[([^\]]*)\] (\S+)$")
UNSAFE = re.compile(r"^  \[BLOCKED\] \[UNSAFE\] \[([^\]]*)\] (\S+)$")
UNKNOWN = re.compile(r"^  \[BLOCKED\] \[UNKNOWN\] \[([^\]]*)\] (\S+)$")
PROTECTED = re.compile(r"^  \[PROTECTED BY URAAM\] (\S+)$")
MISSING = re.compile(r"^  \[NOT INSTALLED\] (\S+)$")
OPERATION = re.compile(r"^  \[WILL (UNINSTALL|DISABLE)\] \[(Recommended|Advanced|Expert)\] (\S+)$")
SUMMARY = re.compile(
    r"^Catalogue: (\d+) selectable, (\d+) Unsafe blocked, (\d+) unknown blocked, (\d+) protected, (\d+) absent\.$"
)


def parse_bash(text: str):
    result = {
        "selectable": [],
        "unsafe": [],
        "unknown": [],
        "protected": [],
        "missing": [],
        "operations": [],
        "summary": None,
        "dry_run": False,
    }
    for line in text.splitlines():
        if match := CANDIDATE.match(line):
            result["selectable"].append((match.group(4), match.group(2)))
        elif match := UNSAFE.match(line):
            result["unsafe"].append(match.group(2))
        elif match := UNKNOWN.match(line):
            result["unknown"].append(match.group(2))
        elif match := PROTECTED.match(line):
            result["protected"].append(match.group(1))
        elif match := MISSING.match(line):
            result["missing"].append(match.group(1))
        elif match := OPERATION.match(line):
            result["operations"].append((match.group(3), match.group(1).lower()))
        elif match := SUMMARY.match(line):
            result["summary"] = tuple(int(match.group(i)) for i in range(1, 6))
        elif "DRY RUN complete" in line:
            result["dry_run"] = True
    return result


def parse_rust(value):
    result = {
        "selectable": [],
        "unsafe": [],
        "unknown": [],
        "protected": [],
        "missing": [],
        "operations": [],
        "summary": None,
        "dry_run": bool(value.get("dry_run")),
    }
    for entry in value.get("entries", []):
        if entry["verdict"] == "SELECTABLE":
            result["selectable"].append((entry["package"], entry["risk"]))
        else:
            reason = entry["reason"]
            if reason == "UNSAFE":
                result["unsafe"].append(entry["package"])
            elif reason == "UNKNOWN":
                result["unknown"].append(entry["package"])
            elif reason in ("PROTECTED", "SINGLE_SEGMENT"):
                result["protected"].append(entry["package"])
            elif reason == "NOT_INSTALLED":
                result["missing"].append(entry["package"])
    result["operations"] = [
        (operation["package"], operation["action"])
        for operation in value.get("operations", [])
    ]
    summary = value.get("summary", {})
    result["summary"] = (
        summary.get("selectable"),
        summary.get("unsafe_blocked"),
        summary.get("unknown_blocked"),
        summary.get("protected"),
        summary.get("missing"),
    )
    return result


def cases():
    inventory = {
        "pm list packages --user 0": {
            "stdout": "package:android\npackage:com.android.systemui\npackage:com.example.rec\npackage:com.example.adv\npackage:com.example.unsafe\npackage:com.example.weird\n"
        },
        "pm list packages -s --user 0": {"stdout": "package:android\npackage:com.android.systemui\n"},
        "pm list packages -3 --user 0": {
            "stdout": "package:com.example.rec\npackage:com.example.adv\npackage:com.example.unsafe\npackage:com.example.weird\n"
        },
    }
    result = [
        Case(
            "mixed profile against mixed inventory",
            [
                "com.example.rec",
                "com.example.adv",
                "com.example.unsafe",
                "com.example.weird",
                "com.android.systemui",
                "com.example.missing",
            ],
            responses=inventory,
            selection="1,2",
        ),
        Case(
            "selection order is preserved",
            ["com.example.rec", "com.example.adv"],
            responses=inventory,
            selection="2,1",
        ),
        Case(
            "no installed package",
            ["com.example.rec", "com.example.adv"],
            responses={"pm list packages --user 0": {"stdout": ""}},
            selection="1",
        ),
        Case(
            "malformed inventory line",
            ["com.example.rec"],
            responses={"pm list packages --user 0": {"stdout": "package:com.example.rec\ntruncated\n"}},
            selection="1",
        ),
        Case(
            "duplicate profile entries",
            ["com.example.rec", "com.example.rec", "com.example.adv"],
            responses=inventory,
            selection="1,2",
        ),
        Case(
            "single segment in inventory only",
            ["com.example.rec"],
            responses=inventory,
            selection="1",
        ),
    ]
    for index in range(20):
        packages = [
            "com.example.rec",
            "com.example.adv",
            "com.example.unsafe",
            "com.example.weird",
            "com.android.systemui",
            "com.example.missing",
        ][: (index % 6) + 1]
        selection = ",".join(str(i) for i in range(1, len(packages) + 1))
        result.append(Case(f"fuzz profile shape {index}", packages, responses=inventory, selection=selection or "1"))
    return result


def main() -> int:
    if not PLAN.exists():
        print(f"missing Rust plan binary: {PLAN}", file=sys.stderr)
        return 2
    stats = {"cases": 0, "verdict_match": 0, "divergences": []}
    with tempfile.TemporaryDirectory(prefix="uraam-plan-diff-") as tmp:
        for index, case in enumerate(cases()):
            stats["cases"] += 1
            workspace = Path(tmp) / str(index)
            workspace.mkdir()
            bash, rust = run_case(case, workspace)
            if bash.returncode != 0 or rust.returncode != 0:
                if bash.returncode != 0 and rust.returncode != 0:
                    # Failure parity: the interactive engine returns 1, the
                    # plan CLI returns a contract code. Both refuse.
                    stats["verdict_match"] += 1
                else:
                    stats["divergences"].append(
                        {
                            "name": case.name,
                            "detail": f"bash rc={bash.returncode} rust rc={rust.returncode} bash_tail={bash.stdout[-300:]!r} rust_err={rust.stderr[-300:]!r}",
                        }
                    )
                continue
            bash_plan = parse_bash(bash.stdout)
            try:
                rust_value = json.loads(rust.stdout)
            except json.JSONDecodeError:
                stats["divergences"].append(
                    {"name": case.name, "detail": f"rust output is not JSON: {rust.stdout[:300]!r}"}
                )
                continue
            rust_plan = parse_rust(rust_value)
            if bash_plan == rust_plan:
                stats["verdict_match"] += 1
            else:
                differences = {
                    key: (bash_plan[key], rust_plan[key])
                    for key in bash_plan
                    if bash_plan[key] != rust_plan[key]
                }
                stats["divergences"].append({"name": case.name, "detail": differences})

    print("== plan differential ==")
    print(f"cases:            {stats['cases']}")
    print(f"identical plans:  {stats['verdict_match']}")
    print(f"divergences:      {len(stats['divergences'])}")
    for divergence in stats["divergences"][:10]:
        print(f"  - {divergence['name']}: {str(divergence['detail'])[:800]}")
    return 1 if stats["divergences"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
