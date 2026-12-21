#!/usr/bin/env python3
"""Differential test: uraam-api.sh (Bash oracle) vs uraam-api-rs.

Both implementations are driven from the same fixture JSON. For Bash, a mock
`adb` (and, for ROOT scenarios, mock `su`/`getprop`/`pm`/`dumpsys`) reads the
fixture and returns the recorded stdout/status. For Rust, the fixture is the
device session itself. Outputs are compared as parsed JSON (key order and
whitespace are normalized by construction), plus exit codes.

No device, ADB, Shizuku, root or network is used. Only this harness runs
Python/Bash; the Rust binary does neither.
"""

from __future__ import annotations

import json
import os
import random
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
RUST = Path(
    os.environ.get(
        "URAAM_API_RS_BIN", REPO / "spike" / "rust-api" / "target" / "release" / "uraam-api-rs"
    )
)
BASH_API = Path(os.environ.get("URAAM_BASH_API", REPO / "uraam-api.sh"))
# Until the separate Bash fix PR is merged, the main-branch oracle does not
# emit protected_packages and still rejects single-segment inventory entries.
# This flag makes those known differences explicit instead of failing CI
# silently; it must be removed once the Bash fix is merged.
ALLOW_PRE_MERGE = os.environ.get("URAAM_ALLOW_PRE_MERGE") == "1"
ENGINE_VERSION = "5.3.0"
SERIAL = "TEST-SERIAL"

BASE_RESPONSES = {
    "getprop ro.product.manufacturer": {"stdout": "Samsung\n"},
    "getprop ro.product.brand": {"stdout": "samsung\n"},
    "getprop ro.product.model": {"stdout": "SM-S926B\n"},
    "getprop ro.build.version.release": {"stdout": "16\n"},
    "getprop ro.build.version.oneui": {"stdout": "8.0\n"},
    "pm list packages --user 0": {
        "stdout": "package:com.example.alpha\npackage:com.example.beta\npackage:com.example.system\n"
    },
    "pm list packages -s --user 0": {"stdout": "package:com.example.system\n"},
    "pm list packages -3 --user 0": {
        "stdout": "package:com.example.alpha\npackage:com.example.beta\n"
    },
    "pm path --user 0 com.example.alpha": {
        "stdout": "package:/data/app/~~abc/com.example.alpha/base.apk\n"
    },
    "dumpsys package com.example.alpha": {
        "stdout": (
            "Package [com.example.alpha] (123):\n"
            "    versionCode=42 minSdk=23 targetSdk=35\n"
            "    versionName=1.2.3\n"
            "    requested permissions:\n"
            "      android.permission.INTERNET\n"
            "      android.permission.CAMERA\n"
            "    install permissions:\n"
            "      android.permission.INTERNET: granted=true\n"
            "    Activities:\n"
            "      com.example.alpha/.MainActivity filter abc\n"
            "      com.example.alpha/com.example.alpha.SettingsActivity filter def\n"
            "    Services:\n"
            "      com.example.alpha/.SyncService\n"
            "    Receivers:\n"
            "      com.example.alpha/.BootReceiver\n"
            "    Providers:\n"
            "      com.example.alpha/.DataProvider\n"
        )
    },
}


class Scenario:
    def __init__(
        self,
        name,
        args,
        responses=None,
        backend="ADB",
        env=None,
        adb_devices=None,
        compare="json",
        run_as_nobody=False,
        bash_api=None,
        pre_merge=False,
    ):
        self.name = name
        self.args = list(args)
        self.responses = dict(BASE_RESPONSES)
        if responses:
            self.responses.update(responses)
        self.backend = backend
        self.env = dict(env or {})
        self.adb_devices = adb_devices
        self.compare = compare
        self.run_as_nobody = run_as_nobody
        self.bash_api = bash_api
        self.pre_merge = pre_merge

    def fixture(self):
        if self.backend == "ADB":
            backend = {"type": "ADB", "serial": SERIAL, "available": True}
        elif self.backend == "ROOT":
            backend = {"type": "ROOT", "serial": "", "available": True}
        elif self.backend == "SHIZUKU":
            backend = {"type": "SHIZUKU", "serial": "", "available": True}
        else:
            backend = None
        data = {
            "engine_version": ENGINE_VERSION,
            "backend": backend,
            "responses": self.responses,
        }
        if self.adb_devices is not None:
            data["adb_devices"] = self.adb_devices
        elif self.backend in ("ROOT", "SHIZUKU"):
            # These scenarios must not be shadowed by a usable ADB mock.
            data["adb_devices"] = "List of devices attached\n"
        return data


MOCK_ADB = r'''#!/usr/bin/env python3
import json, os, sys
fixture = json.load(open(os.environ["MOCK_FIXTURE"], encoding="utf-8"))
args = sys.argv[1:]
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

MOCK_SU = r'''#!/usr/bin/env bash
[[ "${1:-}" == "-c" && -n "${2:-}" ]] || exit 2
exec bash -c "$2"
'''

MOCK_SU_DENY = r'''#!/usr/bin/env bash
exit 1
'''

MOCK_RISH = r'''#!/usr/bin/env bash
if [[ "${1:-}" == "-c" && -n "${2:-}" ]]; then
    exec bash -c "$2"
fi
if (($# == 0)); then
    IFS= read -r handshake || exit 1
    [[ "$handshake" == "exit" ]] && exit 0
fi
exit 2
'''

MOCK_DEVICE_COMMAND = r'''#!/usr/bin/env python3
import json, os, sys
fixture = json.load(open(os.environ["MOCK_FIXTURE"], encoding="utf-8"))
command = os.path.basename(sys.argv[0]) + " " + " ".join(sys.argv[1:])
response = fixture.get("responses", {}).get(command)
if response is None:
    sys.exit(127)
sys.stdout.write(response.get("stdout", ""))
sys.exit(response.get("status", 0))
'''


def write_mockbin(directory: Path, backend: str) -> None:
    directory.mkdir(parents=True, exist_ok=True)
    adb = directory / "adb"
    adb.write_text(MOCK_ADB, encoding="utf-8")
    adb.chmod(0o755)
    if backend in ("ROOT", "SHIZUKU"):
        su = directory / "su"
        su.write_text(MOCK_SU if backend == "ROOT" else MOCK_SU_DENY, encoding="utf-8")
        su.chmod(0o755)
        for name in ("getprop", "pm", "dumpsys"):
            path = directory / name
            path.write_text(MOCK_DEVICE_COMMAND, encoding="utf-8")
            path.chmod(0o755)
    if backend == "SHIZUKU":
        rish = directory / "rish"
        rish.write_text(MOCK_RISH, encoding="utf-8")
        rish.chmod(0o755)


def prepare_scenario(scenario: Scenario, workspace: Path):
    """Write the fixture and mock transports; return (env, fixture_path)."""
    fixture_path = workspace / "fixture.json"
    fixture_path.write_text(json.dumps(scenario.fixture()), encoding="utf-8")
    mockbin = workspace / "mockbin"
    write_mockbin(mockbin, scenario.backend)

    env = dict(os.environ)
    env["PATH"] = f"{mockbin}:{env['PATH']}"
    env["MOCK_FIXTURE"] = str(fixture_path)
    env.pop("ANDROID_SERIAL", None)
    env.pop("PREFIX", None)
    env.update(
        {
            "URAAM_API_MAX_INVENTORY_BYTES": "",
            "URAAM_API_MAX_DUMPSYS_BYTES": "",
            "URAAM_API_MAX_PATHS_BYTES": "",
        }
    )
    if scenario.backend == "ADB":
        env["ANDROID_SERIAL"] = SERIAL
    elif scenario.backend in ("ROOT", "SHIZUKU"):
        env["PREFIX"] = str(workspace / "com.termux" / "files" / "usr")
    for key, value in scenario.env.items():
        if value is None:
            env.pop(key, None)
        else:
            env[key] = value
    return env, fixture_path


def run_scenario(scenario: Scenario, workspace: Path):
    env, fixture_path = prepare_scenario(scenario, workspace)

    bash_command = ["bash", str(scenario.bash_api or BASH_API), *scenario.args]
    if scenario.run_as_nobody:
        bash_command = [
            "setpriv",
            "--reuid=65534",
            "--regid=65534",
            "--clear-groups",
            *bash_command,
        ]
    bash_cwd = scenario.bash_api.parent if scenario.run_as_nobody else REPO
    bash = subprocess.run(
        bash_command,
        cwd=bash_cwd,
        env=env,
        capture_output=True,
        text=True,
        errors="replace",
    )
    rust = subprocess.run(
        [str(RUST), *scenario.args, "--fixture", str(fixture_path)],
        cwd=REPO,
        env=env,
        capture_output=True,
        text=True,
        errors="replace",
    )
    return bash, rust


def normalize(text: str):
    try:
        return ("json", json.loads(text))
    except json.JSONDecodeError:
        return ("text", text)


def compare(scenario: Scenario, bash, rust):
    result = {
        "name": scenario.name,
        "code_match": bash.returncode == rust.returncode,
        "body_match": False,
        "detail": "",
        "bash_rc": bash.returncode,
        "rust_rc": rust.returncode,
    }
    if scenario.compare == "help":
        result["body_match"] = (
            bash.returncode == 0
            and rust.returncode == 0
            and "read-only" in bash.stdout
            and "read-only" in rust.stdout
            and all(
                command in bash.stdout and command in rust.stdout
                for command in ("device-info", "list-packages", "package-info")
            )
        )
    else:
        bash_kind, bash_body = normalize(bash.stdout)
        rust_kind, rust_body = normalize(rust.stdout)
        if ALLOW_PRE_MERGE and isinstance(bash_body, dict) and isinstance(rust_body, dict):
            # Additive field from the Rust side; the Bash fix PR adds it too.
            rust_body = dict(rust_body)
            rust_body.pop("protected_packages", None)
            bash_body = dict(bash_body)
            bash_body.pop("protected_packages", None)
        result["body_match"] = bash_kind == rust_kind and bash_body == rust_body
        if not result["body_match"]:
            result["detail"] = f"bash={bash_body!r} rust={rust_body!r}"
    return result


def base(responses=None, backend="ADB", env=None, adb_devices=None):
    return Scenario(
        "base",
        ["device-info"],
        responses=responses,
        backend=backend,
        env=env,
        adb_devices=adb_devices,
    )


def scenarios():
    cases = []

    def add(name, args, **kwargs):
        cases.append(Scenario(name, args, **kwargs))

    add("device-info ADB", ["device-info"])
    add(
        "device-info disconnected (unauthorized)",
        ["device-info"],
        backend=None,
        adb_devices="List of devices attached\nTEST-SERIAL\tunauthorized\n",
    )
    add("device-info ROOT", ["device-info"], backend="ROOT")
    add("device-info Pixel", ["device-info"], responses={
        "getprop ro.product.manufacturer": {"stdout": "Google\n"},
        "getprop ro.product.brand": {"stdout": "google\n"},
        "getprop ro.build.version.oneui": {"stdout": ""},
        "getprop ro.build.version.release": {"stdout": "14\n"},
    })
    add("device-info control chars", ["device-info"], responses={
        "getprop ro.product.manufacturer": {"stdout": "E\u0000v\u0001il\n"},
        "getprop ro.product.model": {"stdout": "M\u0007\n"},
    })
    add("list-packages ADB", ["list-packages"])
    add(
        "list-packages with single-segment android",
        ["list-packages"],
        responses={
            "pm list packages --user 0": {
                "stdout": "package:android\npackage:com.example.alpha\n"
            },
            "pm list packages -s --user 0": {"stdout": "package:android\n"},
            "pm list packages -3 --user 0": {"stdout": "package:com.example.alpha\n"},
        },
        pre_merge=True,
    )
    add(
        "list-packages with unknown single-segment identity",
        ["list-packages"],
        responses={
            "pm list packages --user 0": {"stdout": "package:frame\n"},
            "pm list packages -s --user 0": {"stdout": "package:frame\n"},
            "pm list packages -3 --user 0": {"stdout": ""},
        },
        pre_merge=True,
    )
    add(
        "list-packages mixed valid and malformed",
        ["list-packages"],
        responses={
            "pm list packages --user 0": {"stdout": "package:android\npackage:bad-name\n"}
        },
    )
    add("list-packages ROOT", ["list-packages"], backend="ROOT")
    add("list-packages no backend", ["list-packages"], backend=None,
        adb_devices="List of devices attached\n")
    add("list-packages inventory timeout", ["list-packages"], responses={
        "pm list packages --user 0": {"status": 124}
    })
    add("list-packages malformed inventory", ["list-packages"], responses={
        "pm list packages --user 0": {"stdout": "package:com.example.alpha\ntruncated\n"}
    })
    add("list-packages empty inventory", ["list-packages"], responses={
        "pm list packages --user 0": {"stdout": ""}
    })
    add("list-packages subset failures", ["list-packages"], responses={
        "pm list packages -s --user 0": {"status": 5},
        "pm list packages -3 --user 0": {"stdout": "garbage\n"},
    })
    add("list-packages both subsets", ["list-packages"], responses={
        "pm list packages -s --user 0": {"stdout": "package:com.example.alpha\n"},
        "pm list packages -3 --user 0": {"stdout": "package:com.example.alpha\n"},
    })
    add(
        "list-packages oversized inventory",
        ["list-packages"],
        env={"URAAM_API_MAX_INVENTORY_BYTES": "16"},
    )
    add(
        "list-packages exact inventory boundary",
        ["list-packages"],
        responses={"pm list packages --user 0": {"stdout": "package:a.b\n"}},
        env={"URAAM_API_MAX_INVENTORY_BYTES": "12"},
    )
    add("package-info full", ["package-info:com.example.alpha"])
    add("package-info ROOT", ["package-info:com.example.alpha"], backend="ROOT")
    # SHIZUKU needs a non-root uid. The harness re-executes the Bash oracle as
    # `nobody` with a world-readable copy of the two scripts; the Rust side is
    # unaffected. `id -u` is 0 in the proot, so without this trick ROOT wins.
    shizuku_oracle = os.environ.get("URAAM_SHIZUKU_ORACLE")
    if shizuku_oracle:
        shizuku_oracle = Path(shizuku_oracle)
        if shizuku_oracle.exists():
            add(
                "device-info SHIZUKU",
                ["device-info"],
                backend="SHIZUKU",
                run_as_nobody=True,
                bash_api=(BASH_API if os.environ.get("URAAM_BASH_API") else shizuku_oracle / "uraam-api.sh"),
            )
            add(
                "list-packages SHIZUKU",
                ["list-packages"],
                backend="SHIZUKU",
                run_as_nobody=True,
                bash_api=(BASH_API if os.environ.get("URAAM_BASH_API") else shizuku_oracle / "uraam-api.sh"),
            )
            add(
                "package-info SHIZUKU",
                ["package-info:com.example.alpha"],
                backend="SHIZUKU",
                run_as_nobody=True,
                bash_api=(BASH_API if os.environ.get("URAAM_BASH_API") else shizuku_oracle / "uraam-api.sh"),
            )
    add("package-info split", ["package-info:com.example.split"], responses={
        "pm path --user 0 com.example.split": {
            "stdout": "package:/data/app/x/base.apk\npackage:/data/app/x/split_config.arm64_v8a.apk\n"
        },
        "dumpsys package com.example.split": {"stdout": "Package [com.example.split]:\n  versionName=SplitFixture\n  Activities:\n    com.example.split/.MainActivity filter\n"},
    })
    add("package-info bad paths", ["package-info:com.example.bad"], responses={
        "pm path --user 0 com.example.bad": {
            "stdout": "relative.apk\npackage:relative.apk\npackage:/data/app/../escape.apk\npackage:/data/app/space name.apk\n"
        }
    })
    add("package-info path timeout", ["package-info:com.example.ptimeout"], responses={
        "pm path --user 0 com.example.ptimeout": {"status": 124}
    })
    add("package-info dumpsys timeout status", ["package-info:com.example.dtimeout"], responses={
        "pm path --user 0 com.example.dtimeout": {"stdout": "package:/data/app/dtimeout/base.apk\n"},
        "dumpsys package com.example.dtimeout": {"status": 124}
    })
    add("package-info partial path failure", ["package-info:com.example.partial"], responses={
        "pm path --user 0 com.example.partial": {
            "status": 23,
            "stdout": "package:/data/app/x/base.apk\n",
        }
    })
    add("package-info dump failure", ["package-info:com.example.dumpfail"], responses={
        "pm path --user 0 com.example.dumpfail": {"stdout": "package:/data/app/dumpfail/base.apk\n"},
        "dumpsys package com.example.dumpfail": {"status": 1, "stdout": "partial\n"},
    })
    add("package-info no sections", ["package-info:com.example.nosections"], responses={
        "pm path --user 0 com.example.nosections": {"stdout": "package:/data/app/nosections/base.apk\n"},
        "dumpsys package com.example.nosections": {"stdout": "Package [com.example.nosections]:\n    versionName=3.0\n    requested permissions:\n      android.permission.INTERNET\n"},
    })
    add("package-info empty sections", ["package-info:com.example.empty"], responses={
        "pm path --user 0 com.example.empty": {"stdout": "package:/data/app/empty/base.apk\n"},
        "dumpsys package com.example.empty": {"stdout": "requested permissions:\n\nActivities:\nServices:\n"},
    })
    add(
        "package-info oversized dumpsys",
        ["package-info:com.example.alpha"],
        env={"URAAM_API_MAX_DUMPSYS_BYTES": "64"},
    )
    add(
        "package-info paths boundary",
        ["package-info:com.example.boundary"],
        responses={
            "pm path --user 0 com.example.boundary": {
                "stdout": "package:/" + "a" * 118 + "\n"
            }
        },
        env={"URAAM_API_MAX_PATHS_BYTES": "128"},
    )
    add(
        "package-info paths overflow",
        ["package-info:com.example.overflow"],
        responses={
            "pm path --user 0 com.example.overflow": {
                "stdout": "package:/" + "a" * 119 + "\n"
            }
        },
        env={"URAAM_API_MAX_PATHS_BYTES": "128"},
    )
    add("package-info invalid id", ["package-info:com..x"])
    add("mutating command refused", ["apply"])
    add("unknown command refused", ["frobnicate"])
    add("no argument", [])
    add("two arguments", ["device-info", "extra"])
    add("help", ["--help"], compare="help")

    anonymized = Path(__file__).resolve().parent / "fixtures" / "real-inventory-anonymized.txt"
    if anonymized.exists():
        add(
            "list-packages anonymized real inventory",
            ["list-packages"],
            responses={
                "pm list packages --user 0": {"stdout": anonymized.read_text(encoding="utf-8")},
                "pm list packages -s --user 0": {"stdout": "package:android\n"},
                "pm list packages -3 --user 0": {"stdout": ""},
            },
            pre_merge=True,
        )

    # Fuzz: deterministic mutations of dumpsys and getprop text.
    rng = random.Random(20261221)
    alphabet = "<>&'\"\\\u0000\u0001\n\r\t é%$[]{}"
    for index in range(60):
        dump = BASE_RESPONSES["dumpsys package com.example.alpha"]["stdout"]
        for _ in range(rng.randint(1, 4)):
            position = rng.randrange(len(dump) + 1)
            if rng.random() < 0.5 and dump:
                cut = min(len(dump), position + rng.randint(1, 12))
                dump = dump[:position] + dump[cut:]
            else:
                dump = dump[:position] + rng.choice(alphabet) + dump[position:]
        add(
            f"fuzz dumpsys {index}",
            ["package-info:com.example.alpha"],
            responses={
                "dumpsys package com.example.alpha": {"stdout": dump},
            },
        )
    for index in range(30):
        value = "".join(rng.choice(alphabet) for _ in range(rng.randint(0, 12)))
        add(
            f"fuzz getprop {index}",
            ["device-info"],
            responses={"getprop ro.product.manufacturer": {"stdout": value + "\n"}},
        )
    return cases


def main() -> int:
    if not RUST.exists():
        print(f"missing Rust API binary: {RUST} (cargo build --release)", file=sys.stderr)
        return 2
    cases = scenarios()
    stats = {
        "cases": len(cases),
        "code_match": 0,
        "body_match": 0,
        "divergences": [],
        "pre_merge_expected": [],
    }
    workspace = Path(tempfile.mkdtemp(prefix="uraam-api-diff-"))
    workspace.chmod(0o755)
    try:
        for index, scenario in enumerate(cases):
            case_dir = workspace / str(index)
            case_dir.mkdir()
            bash, rust = run_scenario(scenario, case_dir)
            result = compare(scenario, bash, rust)
            stats["code_match"] += result["code_match"]
            stats["body_match"] += result["body_match"]
            if not (result["code_match"] and result["body_match"]):
                if ALLOW_PRE_MERGE and scenario.pre_merge:
                    stats["pre_merge_expected"].append(result)
                else:
                    stats["divergences"].append(result)
    finally:
        shutil.rmtree(workspace, ignore_errors=True)

    print("== API differential ==")
    print(f"cases:              {stats['cases']}")
    print(f"same exit code:     {stats['code_match']}")
    print(f"same parsed body:   {stats['body_match']}")
    print(f"pre-merge expected: {len(stats['pre_merge_expected'])}")
    for divergence in stats["pre_merge_expected"]:
        print(f"  - {divergence['name']} (waiting for the Bash fix PR)")
    print(f"divergences:        {len(stats['divergences'])}")
    for divergence in stats["divergences"][:20]:
        print(
            f"  - {divergence['name']}: bash rc={divergence['bash_rc']} "
            f"rust rc={divergence['rust_rc']}"
        )
        if divergence["detail"]:
            print(f"    {divergence['detail'][:500]}")
    return 1 if stats["divergences"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
