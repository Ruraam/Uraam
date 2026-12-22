#!/usr/bin/env python3
"""Differential test: Python profile validator vs Rust profile validator.

Each case is materialized as a throwaway repository root (Configs/debloat,
Configs/uad, scripts/validate-debloat-json.py). The Python script derives its
ROOT from its own location, and the Rust binary is given --root, so both see
exactly the same tree. Verdicts (exit codes) must match; error text is also
compared after normalizing parser-specific tails.

Only this harness uses Python. The Rust binary never invokes Python or Bash.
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
    os.environ.get("URAAM_CORE_BIN", REPO / "spike" / "rust-core" / "target" / "release" / "uraam-core")
)
PY_VALIDATOR = REPO / "scripts" / "validate-debloat-json.py"

DEFAULT_CATALOGUE = json.dumps(
    {
        "com.example.recommended": {"removal": "Recommended", "list": "Oem"},
        "com.example.advanced": {"removal": "Advanced", "list": "Oem"},
        "com.example.unsafe": {"removal": "Unsafe", "list": "Oem"},
        "com.example.nullremoval": {"removal": None, "list": "Oem"},
        "com.example.numberremoval": {"removal": 7, "list": "Oem"},
    }
)

DEFAULT_MANIFEST = json.dumps({"source_revision": "deadbeefcafebabe"})


def profile(packages, **overrides):
    data = {
        "name": "fixture",
        "description": "fixture",
        "author": "fixture",
        "version": "1.0",
        "apps": [{"packageName": package} for package in packages],
    }
    data.update(overrides)
    return json.dumps(data)


class Case:
    def __init__(
        self,
        name,
        profiles,
        args=(),
        catalogue=DEFAULT_CATALOGUE,
        manifest=DEFAULT_MANIFEST,
        extras=None,
        symlinks=None,
        expected_divergence=None,
    ):
        self.name = name
        self.profiles = profiles
        self.args = list(args)
        self.catalogue = catalogue
        self.manifest = manifest
        self.extras = extras or {}
        self.symlinks = symlinks or {}
        self.expected_divergence = expected_divergence


def write_tree(root: Path, case: Case) -> None:
    debloat = root / "Configs" / "debloat"
    uad = root / "Configs" / "uad"
    scripts = root / "scripts"
    for directory in (debloat, uad, scripts):
        directory.mkdir(parents=True, exist_ok=True)
    (uad / "uad_lists.json").write_text(case.catalogue, encoding="utf-8")
    if case.manifest is not None:
        (uad / "source.json").write_text(case.manifest, encoding="utf-8")
    shutil.copyfile(PY_VALIDATOR, scripts / "validate-debloat-json.py")
    for name, content in case.profiles.items():
        path = debloat / name
        if isinstance(content, bytes):
            path.write_bytes(content)
        else:
            path.write_text(content, encoding="utf-8")
    for name, content in case.extras.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(content, bytes):
            path.write_bytes(content)
        else:
            path.write_text(content, encoding="utf-8")
    for name, target in case.symlinks.items():
        link = debloat / name
        link.symlink_to(target)


def run_both(case: Case):
    with tempfile.TemporaryDirectory(prefix="uraam-diff-") as tmp:
        root = Path(tmp)
        write_tree(root, case)
        python = subprocess.run(
            [sys.executable, str(root / "scripts" / "validate-debloat-json.py"), *case.args],
            cwd=root,
            capture_output=True,
            text=True,
            errors="replace",
        )
        rust = subprocess.run(
            [str(RUST), "validate-profiles", "--root", str(root), *case.args],
            cwd=root,
            capture_output=True,
            text=True,
            errors="replace",
        )
        return python, rust


def error_lines(stdout: str):
    lines = stdout.splitlines()
    header = "URAAM debloat configuration validation FAILED:"
    if header not in lines:
        return None
    rest = lines[lines.index(header) + 1 :]
    return [line[3:] for line in rest if line.startswith(" - ")]


DYNAMIC_MARKERS = (
    ": invalid JSON: ",
    ".packageName is not a valid Android package ID: ",
    " has UAD removal=",
)


def normalize_error(line: str) -> str:
    for marker in DYNAMIC_MARKERS:
        if marker in line:
            return line.split(marker)[0] + marker
    return line


def compare(case: Case, python, rust):
    result = {
        "case": case.name,
        "verdict_match": python.returncode == rust.returncode,
        "stdout_match": python.stdout == rust.stdout,
        "errors_match": True,
        "python_rc": python.returncode,
        "rust_rc": rust.returncode,
        "detail": "",
    }
    py_errors = error_lines(python.stdout)
    rs_errors = error_lines(rust.stdout)
    if python.returncode == 1 and py_errors is None:
        result["detail"] = "Python crashed before the validator could report (message not comparable)"
        return result
    if py_errors is not None and rs_errors is not None:
        result["errors_match"] = [normalize_error(e) for e in py_errors] == [
            normalize_error(e) for e in rs_errors
        ]
        if not result["errors_match"]:
            result["detail"] = f"python={py_errors!r} rust={rs_errors!r}"
    elif py_errors is not None or rs_errors is not None:
        result["errors_match"] = False
        result["detail"] = f"one side reported errors: python={py_errors!r} rust={rs_errors!r}"
    return result


def real_repo_cases():
    cases = [Case("real: all profiles", {})]
    files = sorted((REPO / "Configs" / "debloat").glob("*.json"))
    cases.append(Case("real: all files explicitly", {}, args=[str(f.relative_to(REPO)) for f in files]))
    cases.append(Case("real: one file twice", {}, args=[str(files[0].relative_to(REPO))] * 2))
    cases.append(Case("real: absolute path", {}, args=[str(files[0])]))
    return cases


def fixture_cases():
    cases = [
        Case("valid Safe profile", {"Safe-Test.json": profile(["com.example.recommended"])}),
        Case(
            "valid non-Safe profile with absent package",
            {"Other.json": profile(["com.example.absent"])},
        ),
        Case("Safe with Advanced", {"Safe-Test.json": profile(["com.example.advanced"])}),
        Case("Safe with Unsafe", {"Safe-Test.json": profile(["com.example.unsafe"])}),
        Case(
            "Safe with null removal",
            {"Safe-Test.json": profile(["com.example.nullremoval"])},
        ),
        Case(
            "Safe with numeric removal",
            {"Safe-Test.json": profile(["com.example.numberremoval"])},
        ),
        Case(
            "Safe with absent package",
            {"Safe-Test.json": profile(["com.example.absent"])},
        ),
        Case("Safe with empty apps", {"Safe-Test.json": profile([])}),
        Case(
            "duplicate package IDs",
            {"Other.json": profile(["com.example.recommended", "com.example.recommended"])},
        ),
        Case("invalid JSON", {"Broken.json": "{\"name\": "}),
        Case("top-level array", {"Array.json": "[]"}),
        Case("top-level string", {"String.json": "\"hello\""}),
        Case("missing metadata", {"Empty.json": "{}"}),
        Case(
            "whitespace metadata including ASCII separators",
            {
                "Space.json": json.dumps(
                    {
                        "name": " ",
                        "description": "\u001c",
                        "author": "\u00a0",
                        "version": "\u3000",
                        "apps": [],
                    }
                )
            },
        ),
        Case("apps not an array", {"Apps.json": json.dumps({"name": "n", "description": "d", "author": "a", "version": "1", "apps": {}})}),
        Case(
            "app entry not an object",
            {"App.json": json.dumps({"name": "n", "description": "d", "author": "a", "version": "1", "apps": ["com.example.recommended"]})},
        ),
        Case(
            "packageName missing",
            {"App.json": json.dumps({"name": "n", "description": "d", "author": "a", "version": "1", "apps": [{}]})},
        ),
        Case(
            "packageName empty",
            {"App.json": json.dumps({"name": "n", "description": "d", "author": "a", "version": "1", "apps": [{"packageName": ""}]})},
        ),
        Case(
            "packageName non-string",
            {"App.json": json.dumps({"name": "n", "description": "d", "author": "a", "version": "1", "apps": [{"packageName": 7}]})},
        ),
    ]

    malformed = [
        "com..x",
        "com.x.",
        ".com.x",
        "1com.x",
        "com.1x",
        "com.x y",
        "com.x\ny",
        "com.x<y>",
        "com.x\u0000y",
        "com.ex\u00e4mple",
        "android",
        "com.x-y",
        "com.x/../y",
        "com.x\u001cy",
    ]
    for index, value in enumerate(malformed):
        cases.append(
            Case(
                f"malformed ID {index}: {value!r}",
                {"Other.json": profile([value])},
            )
        )

    cases.extend(
        [
            Case(
                "catalogue empty",
                {"Other.json": profile([])},
                catalogue="{}",
            ),
            Case(
                "catalogue non-object",
                {"Other.json": profile([])},
                catalogue="[]",
            ),
            Case(
                "catalogue invalid JSON",
                {"Other.json": profile([])},
                catalogue="{",
            ),
            Case(
                "manifest missing",
                {"Other.json": profile(["com.example.recommended"])},
                manifest=None,
            ),
            Case(
                "requested file outside config dir",
                {},
                args=["Docs/README.md"],
                extras={"Docs/README.md": "x"},
            ),
            Case(
                "requested file missing",
                {},
                args=["Configs/debloat/nope.json"],
            ),
            Case(
                "requested non-json file",
                {"notes.txt": "{}"},
                args=["Configs/debloat/notes.txt"],
            ),
            Case(
                "requested directory named .json",
                {},
                args=["Configs/debloat/dir.json"],
                extras={"Configs/debloat/dir.json/placeholder": "x"},
            ),
            Case(
                "no profiles",
                {},
            ),
            Case(
                "invalid UTF-8 profile",
                {"Bad.json": b'{"name": "\xff"}'},
            ),
            Case(
                "catalogue with nested records",
                {"Safe-Test.json": profile(["com.example.nested"])},
                catalogue=json.dumps(
                    {
                        "outer": {
                            "packageName": "com.example.nested",
                            "removal": "Recommended",
                        }
                    }
                ),
            ),
            Case(
                "NaN in an extra field (Python accepts, strict JSON does not)",
                {
                    "Other.json": '{"name": "n", "description": "d", "author": "a", "version": "1", "extra": NaN, "apps": []}'
                },
                expected_divergence="Python's json module accepts NaN; RFC 8259 JSON and serde_json reject it. Rust is right, and the file is not valid JSON.",
            ),
        ]
    )
    return cases


def fuzz_cases(seed=20261221, count=120):
    rng = random.Random(seed)
    sources = sorted((REPO / "Configs" / "debloat").glob("*.json"))
    rng.shuffle(sources)
    sources = sources[:6]
    alphabet = list("<>&'\"\\\u0000\u001c\u001f\n\r\t ") + ["NaN", "{}", "[]", "1e999"]
    cases = []
    for index in range(count):
        source = sources[index % len(sources)]
        text = source.read_text(encoding="utf-8")
        for _ in range(rng.randint(1, 4)):
            choice = rng.random()
            position = rng.randrange(len(text) + 1)
            if choice < 0.35 and text:
                cut = min(len(text), position + rng.randint(1, 20))
                text = text[:position] + text[cut:]
            elif choice < 0.7:
                text = text[:position] + rng.choice(alphabet) + text[position:]
            elif choice < 0.85:
                text = text[:position] + text[position : position + rng.randint(1, 40)] + text[position:]
            else:
                text = text.replace("Safe-", "", 1) if "Safe-" in text else text.replace("Other", "Safe-Other", 1)
        name = source.name if index % 3 else "Safe-Mutated.json"
        cases.append(Case(f"fuzz {index} ({name})", {name: text}))
    return cases


def main() -> int:
    if not RUST.exists():
        print(f"missing Rust binary: {RUST} (run cargo build --release)", file=sys.stderr)
        return 2
    cases = real_repo_cases() + fixture_cases() + fuzz_cases()
    stats = {
        "cases": len(cases),
        "verdict_match": 0,
        "exact_stdout": 0,
        "normalized_errors": 0,
        "message_only_divergences": [],
        "verdict_divergences": [],
        "expected_divergences": [],
    }
    for case in cases:
        python, rust = run_both(case)
        result = compare(case, python, rust)
        if result["verdict_match"]:
            stats["verdict_match"] += 1
        if result["stdout_match"]:
            stats["exact_stdout"] += 1
        if result["errors_match"]:
            stats["normalized_errors"] += 1
        if not result["verdict_match"]:
            if case.expected_divergence:
                stats["expected_divergences"].append((result, case.expected_divergence))
            else:
                stats["verdict_divergences"].append(result)
        elif not result["stdout_match"]:
            stats["message_only_divergences"].append(result)

    print("== validator differential ==")
    print(f"cases:                     {stats['cases']}")
    print(f"same exit verdict:         {stats['verdict_match']}")
    print(f"identical stdout:          {stats['exact_stdout']}")
    print(f"same normalized errors:    {stats['normalized_errors']}")
    print(f"expected verdict diffs:    {len(stats['expected_divergences'])}")
    for result, reason in stats["expected_divergences"]:
        print(f"  - {result['case']}: python rc={result['python_rc']} rust rc={result['rust_rc']}")
        print(f"    reason: {reason}")
    print(f"unexpected verdict diffs:  {len(stats['verdict_divergences'])}")
    for result in stats["verdict_divergences"]:
        print(f"  - {result['case']}: python rc={result['python_rc']} rust rc={result['rust_rc']} {result['detail']}")
    print(f"message-only differences:  {len(stats['message_only_divergences'])}")
    for result in stats["message_only_divergences"][:10]:
        print(f"  - {result['case']}: {result['detail']}")
    return 1 if stats["verdict_divergences"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
