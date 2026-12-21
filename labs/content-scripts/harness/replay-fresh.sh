#!/usr/bin/env bash
# Work order 62 (checks/replay): rerun everything from an empty temporary directory with the
# locked dependencies, take timing samples, then clean up and prove the cleanup.
#   harness/replay-fresh.sh <out-dir> [samples=5]
# Steps: clone the trunk at the recorded base into a new temp dir; export the current
# experimental tree as a checkpoint and restore it there (the same path a new person takes);
# build offline with --locked into a fresh target dir; run the one-command regression
# (harness/regress.sh) once against the recorded baseline; time <samples> runs each of the
# Rust tests and the interface tests; report load, samples, P50/P95/max, failures and cleanup.
# The v8 prebuilt library is taken from RUSTY_V8_ARCHIVE (default: the one this tree already
# built with), so nothing is downloaded.
set -euo pipefail
cd "$(dirname "$0")/.."
LAB=$(pwd); SRC=$(cd ../.. && pwd)
out=${1:?usage: replay-fresh.sh <out-dir> [samples]}; n=${2:-5}
mkdir -p "$out"; out=$(cd "$out" && pwd)
base=$(git -C "$SRC" rev-parse HEAD)
export RUSTY_V8_ARCHIVE=${RUSTY_V8_ARCHIVE:-$LAB/target/debug/gn_out/obj/librusty_v8.a}
[ -f "$RUSTY_V8_ARCHIVE" ] || { echo "RUSTY_V8_ARCHIVE not found: $RUSTY_V8_ARCHIVE" >&2; exit 2; }
root=$(mktemp -d /tmp/cs-fresh-XXXXXX)
log="$out/62-replay.log"; : > "$log"
ms() { date +%s%3N; }
note() { printf '%s\n' "$*" | tee -a "$log"; }

note "base $base"
note "root $root"
note "load $(cut -d' ' -f1-3 /proc/loadavg) cpus $(nproc) mem_avail_mb $(awk '/MemAvailable/{print int($2/1024)}' /proc/meminfo) disk_avail_before $(df -Pm /tmp | awk 'NR==2{print $4}')MB"
note "tools $(cargo --version) / node $(node --version)"

t0=$(ms)
git clone -q "$SRC" "$root/src"; git -C "$root/src" checkout -q "$base"
harness/checkpoint.sh export "$SRC" "$root/ckpt" fresh > /dev/null
harness/checkpoint.sh restore "$root/ckpt/fresh.tar.gz" "$root/ckpt/fresh.manifest" "$root/src" | tee -a "$log"
note "restore_ms $(( $(ms) - t0 ))"

cd "$root/src/labs/content-scripts"
export CARGO_TARGET_DIR="$root/target"
t0=$(ms); cargo build --workspace --tests --locked --offline -q 2>>"$log"; note "cold_build_ms $(( $(ms) - t0 ))"
note "target_mb $(du -sm "$root/target" | cut -f1)"

t0=$(ms)
if REGRESS_KEEP="$root/regress" harness/regress.sh >> "$log" 2>&1; then note "regress ok"; rf=0; else note "regress FAILED"; rf=1; fi
note "regress_ms $(( $(ms) - t0 ))"
cp "$root/regress/compare.txt" "$out/62-compare.txt"; cp "$root/regress/selftest.txt" "$out/62-selftest.txt"

samples() { # name, command...
  local name=$1; shift; local f=0; : > "$root/$name.ms"
  for i in $(seq 1 "$n"); do
    local s; s=$(ms)
    if "$@" > "$root/$name.$i.log" 2>&1; then :; else f=$((f + 1)); fi
    echo $(( $(ms) - s )) >> "$root/$name.ms"
  done
  sort -n "$root/$name.ms" > "$root/$name.sorted"
  local p50 p95 max
  # Same rank rule as cs_harness::timing::quantile: the ascending ceil(p*n)-th value.
  p50=$(awk -v n="$n" 'NR==int((n+1)/2)' "$root/$name.sorted")
  p95=$(awk -v n="$n" 'BEGIN{k=int((95*n+99)/100)} NR==k' "$root/$name.sorted")
  max=$(tail -1 "$root/$name.sorted")
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$name" "$n" "$p50" "$p95" "$max" "$f" "$(paste -sd, "$root/$name.ms")" >> "$out/62-replay.tsv"
}
printf 'step\tsamples\tp50_ms\tp95_ms\tmax_ms\tfailures\tall_ms\n' > "$out/62-replay.tsv"
samples cargo_test cargo test --workspace --locked --offline -q
samples ui_test bash -c 'cd ui && NODE_DISABLE_COMPILE_CACHE=1 npm test'
cat "$out/62-replay.tsv" | tee -a "$log"
note "load_after $(cut -d' ' -f1-3 /proc/loadavg)"

cd /
rm -rf -- "$root"
if [ -e "$root" ]; then note "cleanup FAILED: $root"; exit 1; fi
note "cleanup ok: removed $root; disk_avail_after $(df -Pm /tmp | awk 'NR==2{print $4}')MB"
left=$(find /tmp -maxdepth 1 -name 'cs-regress-*' -newer "$log" 2>/dev/null | wc -l)
note "stray_temp_dirs $left"
exit $rf
