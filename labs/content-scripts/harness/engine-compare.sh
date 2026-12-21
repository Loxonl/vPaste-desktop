#!/usr/bin/env bash
# PR4: QuickJS-NG (rquickjs) vs V8 (rusty_v8), measured on this machine. Since 2026-12-15 the
# first release uses QuickJS-NG only (default feature); V8 is built here only as the explicit
# comparison backend (--features v8).
#   harness/engine-compare.sh <out-dir> [speed-runs=200] [cold-runs=50]
# Builds engine/examples/engine_bench.rs four times with vPaste's release profile
# (lto, codegen-units=1, strip, panic=abort; set here by env, no manifest change):
# no engine / quickjs only / v8 only / both. Then, each in its own process:
#   size   file bytes and gzip -9 bytes of each binary; increment = minus the no-engine build
#   cold   new process -> first engine -> first local.trim result, <cold-runs> times
#   speed  warm engine create, and one local.trim run (fresh engine each run) at
#          1 KB / 72 KB / 1.2 MB / 4.7 MB, plus the six K5 samples; P50 / P95
#   mem    VmRSS / VmHWM from /proc/self/status: start, one idle engine, after the sample
#          set (peak = VmHWM), after drop; and ten idle engines in a fresh process. 3 runs each.
#   life   phase 2 D2: RSS over 1000 back-to-back 64 KiB runs, host cancel lag, engine destroy
#          time, and the next run after a heap cap / deadline / script error
#   tests  cs-engine tests per feature set, e06 in release, and the 220 harness evidence
#          pairs compared field by field (everything but the engine name).
# Nothing is downloaded: offline, v8 from RUSTY_V8_ARCHIVE.
set -euo pipefail
cd "$(dirname "$0")/.."
LAB=$(pwd)
out=${1:?usage: engine-compare.sh <out-dir> [speed-runs] [cold-runs]}; n=${2:-200}; c=${3:-50}
mkdir -p "$out"; out=$(cd "$out" && pwd)
export RUSTY_V8_ARCHIVE=${RUSTY_V8_ARCHIVE:-$LAB/target/debug/gn_out/obj/librusty_v8.a}
[ -f "$RUSTY_V8_ARCHIVE" ] || { echo "RUSTY_V8_ARCHIVE not found: $RUSTY_V8_ARCHIVE" >&2; exit 2; }
tgt=$(mktemp -d /tmp/cs-engine-compare-XXXXXX)
bin="$tgt/bin"; mkdir -p "$bin"
{
  echo "date $(date -u +%FT%TZ)"
  echo "cpu $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2- | sed 's/^ //') x$(nproc)"
  echo "mem_total_mb $(awk '/MemTotal/{print int($2/1024)}' /proc/meminfo) load $(cut -d' ' -f1-3 /proc/loadavg)"
  echo "rustc $(rustc --version) / cargo $(cargo --version)"
  echo "v8 archive $(stat -c%s "$RUSTY_V8_ARCHIVE") bytes, gzip -6 $(gzip -6 -c "$RUSTY_V8_ARCHIVE" | wc -c) bytes"
} > "$out/env.txt"

for cfg in none quickjs v8 both; do
  case $cfg in none) F=(--no-default-features);; quickjs) F=(--no-default-features --features quickjs);;
               v8) F=(--no-default-features --features v8);; both) F=(--features v8);; esac
  s=$(date +%s)
  CARGO_TARGET_DIR="$tgt/target" CARGO_PROFILE_RELEASE_LTO=true CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  CARGO_PROFILE_RELEASE_STRIP=true CARGO_PROFILE_RELEASE_PANIC=abort \
    cargo build -q --offline --locked --release -p cs-engine --example engine_bench "${F[@]}"
  cp "$tgt/target/release/examples/engine_bench" "$bin/$cfg"
  printf '%s\t%s\t%s\t%s\n' "$cfg" "$(stat -c%s "$bin/$cfg")" "$(gzip -9 -c "$bin/$cfg" | wc -c)" "$(( $(date +%s)-s ))" >> "$out/size.tsv"
done
sed -i '1i config\tbytes\tgzip9_bytes\tbuild_seconds' "$out/size.tsv"

python3 -I - "$bin" "$c" > "$out/cold.jsonl" <<'EOF'
import json, subprocess, sys, time
b, n = sys.argv[1], int(sys.argv[2])
def pct(v, p): v = sorted(v); return int(v[round((len(v) - 1) * p)])
for e in ("quickjs", "v8"):
    k = {"processWallMicros": [], "firstCreateMicros": [], "firstTrimMicros": [], "mainToFirstResultMicros": []}
    for _ in range(n):
        t = time.perf_counter()
        d = json.loads(subprocess.run([f"{b}/{e}", "cold", e], capture_output=True, text=True, check=True).stdout)
        k["processWallMicros"].append((time.perf_counter() - t) * 1e6)
        for x in list(k)[1:]: k[x].append(d[x])
    print(json.dumps({"engine": e, "runs": n, **{x: {"p50": pct(v, .5), "p95": pct(v, .95)} for x, v in k.items()}}, sort_keys=True))
EOF
for e in quickjs v8; do "$bin/$e" speed $e "$n"; done > "$out/speed.jsonl"
for e in quickjs v8; do for i in 1 2 3; do "$bin/$e" mem $e; done; for i in 1 2 3; do "$bin/$e" idle10 $e; done; done > "$out/mem.jsonl"
for e in quickjs v8; do "$bin/$e" life $e 1000; done > "$out/life.jsonl"
"$bin/both" cold quickjs > "$out/both-binary.jsonl"; "$bin/both" cold v8 >> "$out/both-binary.jsonl"

{
  for cfg in quickjs v8 both; do
    case $cfg in quickjs) F=(--no-default-features --features quickjs);; v8) F=(--no-default-features --features v8);; both) F=(--features v8);; esac
    echo "== cs-engine tests, features: $cfg"
    cargo test -q --offline --locked -p cs-engine "${F[@]}" 2>&1 | grep -E '^test result|FAILED|panicked' || true
  done
  echo "== e06 in release (both engines)"
  cargo test -q --offline --locked --release -p cs-engine --features v8 --test e06 2>&1 | grep -E '^test result|FAILED|panicked' || true
} > "$out/tests.txt"
ev=${CS_EVIDENCE:?set CS_EVIDENCE to the evidence directory to compare (see RERUN.md)}
python3 -I - "$ev" >> "$out/tests.txt" <<'EOF'
import glob, json, os, sys
same = diff = 0
for f in sorted(glob.glob(sys.argv[1] + "/*-quickjs.json")):
    a, b = json.load(open(f)), json.load(open(f[:-len("quickjs.json")] + "v8.json"))
    a.pop("engine"); b.pop("engine")
    same, diff = (same + 1, diff) if a == b else (same, diff + 1)
print(f"== harness evidence pairs: {same + diff} cases, identical except engine name {same}, different {diff}")
EOF
case "$tgt" in /tmp/cs-engine-compare-??????) rm -r -- "$tgt";; esac
[ ! -e "$tgt" ] && echo "cleanup ok: $tgt gone" >> "$out/env.txt"
echo "written: $out"
