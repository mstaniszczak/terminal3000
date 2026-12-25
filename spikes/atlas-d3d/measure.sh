#!/usr/bin/env bash
# Runs every measurement of the spike, one process at a time, and keeps the raw
# JSON lines in results/. Takes about eight minutes. Git Bash, from any directory:
#   bash measure.sh
set -euo pipefail
cd "$(dirname "$0")"

cargo build --release --locked
exe=./target/release/atlas-d3d-spike.exe
out=results
mkdir -p "$out"

configs=("--device hardware" "--device hardware --lean" "--device warp" "--device warp --lean")

# Empties the file, then appends the output of every run to it.
: >"$out/startup.jsonl"
: >"$out/bench.jsonl"
: >"$out/paced.jsonl"
: >"$out/idle.jsonl"

# Configurations are word-split on purpose.
# shellcheck disable=SC2086
for config in "${configs[@]}"; do
    echo "startup: $config"
    "$exe" $config --startup-runs 10 >>"$out/startup.jsonl"
    "$exe" $config --parallel-device --startup-runs 10 >>"$out/startup.jsonl"
done
echo "startup without IME (diagnostic)"
"$exe" --no-ime --startup-runs 10 >"$out/startup-no-ime.jsonl"
"$exe" --trace-modules --startup-runs 3 >"$out/startup-modules.jsonl"

# shellcheck disable=SC2086
for config in "${configs[@]}"; do
    echo "bench: $config"
    "$exe" $config --bench 500 >>"$out/bench.jsonl"
    "$exe" $config --bench-row 500 >>"$out/bench.jsonl"
    "$exe" $config --blend single --bench 500 >>"$out/bench.jsonl"
done
# The default hardware device without tearing presents.
"$exe" --no-tearing --bench 500 >>"$out/bench.jsonl"
"$exe" --no-tearing --bench-row 500 >>"$out/bench.jsonl"
# Whether this throttles Present(0) to the refresh rate has not been stable.
: >"$out/no-tearing-repeat.jsonl"
for _ in 1 2 3 4 5 6; do
    "$exe" --no-tearing --bench 500 >>"$out/no-tearing-repeat.jsonl"
done

# Two passes, to see how far repeated runs differ.
for pass in 1 2; do
    # shellcheck disable=SC2086
    for config in "${configs[@]}"; do
        echo "paced, pass $pass: $config"
        "$exe" $config --paced-ms 10000 --mode full >>"$out/paced.jsonl"
        "$exe" $config --paced-ms 10000 --mode row >>"$out/paced.jsonl"
        "$exe" $config --blend single --paced-ms 10000 --mode full >>"$out/paced.jsonl"
    done
done

# shellcheck disable=SC2086
for config in "${configs[@]}"; do
    echo "idle: $config"
    "$exe" $config --run-ms 30000 >>"$out/idle.jsonl"
done

# Resize, minimise, restore and the partial-redraw check.
: >"$out/self-test.jsonl"
# shellcheck disable=SC2086
for config in "${configs[@]}"; do
    "$exe" $config --self-test >>"$out/self-test.jsonl"
    "$exe" $config --blend single --self-test >>"$out/self-test.jsonl"
done

"$exe" --exit-after-first-frame --capture target/first-hardware.png >/dev/null
"$exe" --device warp --exit-after-first-frame --capture target/first-warp.png >/dev/null

stat -c 'exe bytes: %s' "$exe"
echo "packages in Cargo.lock: $(grep -c '^\[\[package\]\]' Cargo.lock)"
