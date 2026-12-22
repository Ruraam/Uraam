#!/usr/bin/env bash
# Validation timing: Rust core vs the Python validator, same machine, same
# 31 profiles. Method: 3 warm-up runs, then RUNS timed runs (default 31) of
# the whole process, wall clock with `date +%s%N`, output discarded. Reported
# value is the median in microseconds, with min/max for honesty.
#
#   RUNS=31 bash spike/rust-core/differential/bench.sh
#
# This is a spike benchmark, not a release claim: it measures process startup
# plus validation, which is exactly what a CI gate or CLI invocation pays.

set -euo pipefail

HERE="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd -P "$HERE/../../.." && pwd)"
RUST="${URAAM_CORE_BIN:-$REPO/spike/rust-core/target/release/uraam-core}"
RUNS="${RUNS:-31}"

[[ -x "$RUST" ]] || { echo "missing Rust binary: $RUST (run cargo build --release)" >&2; exit 2; }

measure() {
    local label="$1"
    shift
    local -a samples=()
    local i start end
    for ((i = 0; i < 3; i++)); do "$@" >/dev/null 2>&1 || true; done
    for ((i = 0; i < RUNS; i++)); do
        start=$(date +%s%N)
        "$@" >/dev/null 2>&1
        end=$(date +%s%N)
        samples+=("$(( (end - start) / 1000 ))")
    done
    printf '%s\n' "${samples[@]}" | sort -n | awk -v label="$label" -v runs="$RUNS" '
        { values[NR] = $1 }
        END {
            n = NR
            median = (n % 2) ? values[(n + 1) / 2] : (values[n / 2] + values[n / 2 + 1]) / 2
            printf "%-10s runs=%d median=%d us  min=%d us  max=%d us\n", label, runs, median, values[1], values[n]
        }'
}

cd "$REPO"
echo "machine: $(uname -m) $(uname -s) | $(python3 --version)"
# Baselines: process startup only, so the difference is not over-claimed.
measure "py-base" python3 -c pass
measure "rs-base" "$RUST" --help
measure "python" python3 scripts/validate-debloat-json.py
measure "rust" "$RUST" validate-profiles --root "$REPO"
