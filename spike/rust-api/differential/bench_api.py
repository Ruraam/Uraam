#!/usr/bin/env python3
"""Read-only command latency: Bash API vs Rust API, same fixtures, same host.

Method: after 3 warm-up runs, RUNS (default 31) timed runs of the whole
process, wall clock with time.perf_counter, stdout/stderr discarded. The
reported value is the median in milliseconds, with min/max for honesty.
Process startup is included for both and measured separately as a baseline.
"""

from __future__ import annotations

import statistics
import subprocess
import tempfile
import time
from pathlib import Path

import api_diff as differential

RUNS = int(__import__("os").environ.get("RUNS", "31"))
DEVNULL = subprocess.DEVNULL


def measure(command, env, cwd: Path):
    for _ in range(3):
        subprocess.run(command, env=env, cwd=cwd, stdout=DEVNULL, stderr=DEVNULL)
    samples = []
    for _ in range(RUNS):
        start = time.perf_counter()
        subprocess.run(command, env=env, cwd=cwd, stdout=DEVNULL, stderr=DEVNULL)
        samples.append((time.perf_counter() - start) * 1000.0)
    samples.sort()
    return statistics.median(samples), samples[0], samples[-1]


def main() -> int:
    if not differential.RUST.exists():
        print(f"missing Rust API binary: {differential.RUST}", file=__import__("sys").stderr)
        return 2
    commands = [
        ("device-info", ["device-info"]),
        ("list-packages", ["list-packages"]),
        ("package-info", ["package-info:com.example.alpha"]),
    ]
    print(f"RUNS={RUNS}  rust={differential.RUST}")
    with tempfile.TemporaryDirectory(prefix="uraam-api-bench-") as tmp:
        workspace = Path(tmp)
        base_env = dict(__import__("os").environ)
        bash_base = measure(["bash", "-c", "true"], base_env, differential.REPO)
        rust_base = measure(
            [str(differential.RUST), "--help"], base_env, differential.REPO
        )
        print(
            f"baseline    bash={bash_base[0]:8.3f} ms   rust={rust_base[0]:8.3f} ms"
        )
        for name, args in commands:
            scenario = differential.Scenario(name, args)
            env, fixture = differential.prepare_scenario(scenario, workspace)
            bash = measure(
                ["bash", str(differential.BASH_API), *args], env, differential.REPO
            )
            rust = measure(
                [str(differential.RUST), *args, "--fixture", str(fixture)],
                env,
                differential.REPO,
            )
            print(
                f"{name:12} bash median={bash[0]:8.3f} ms (min {bash[1]:7.3f}, max {bash[2]:7.3f})"
                f"  rust median={rust[0]:8.3f} ms (min {rust[1]:7.3f}, max {rust[2]:7.3f})"
            )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
