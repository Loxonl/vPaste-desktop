#!/usr/bin/env bash
# P5-05: one repeatable entry for the lab. Reports the environment and runs named suites,
# writing what actually happened (engine, mode, design digest, cache, skips, exit codes).
#
#   bash harness/cs-entry.sh env                 # environment report only (no build)
#   bash harness/cs-entry.sh suite <name>...     # run suites, then print the report table
#   bash harness/cs-entry.sh list                # suites and what they run
#
# Suites: default (cargo test --workspace), ui (node --test), regress (harness/regress.sh),
#   child (P6 real child-process matrix), race (P7 transaction races), catalog (P10 lifecycle),
#   author (P9 author tools: checker, guide, four paths, demo), perf-smoke (P12 bounded smoke), day (P19 same-library day),
#   selftest (checkpoint-selftest).
# Every suite that cannot run says why (SKIP <reason>) and never counts as passed.
# Existing commands (cargo test, node --test, regress.sh) keep working unchanged; this only
# wraps them. Report: $CS_REPORT_DIR (default: a new temp dir), files env.tsv and suites.tsv.
# Works with bash 3.2 (no associative arrays, no mapfile).
set -uo pipefail
cd "$(dirname "$0")/.."
LAB=$(pwd)
REPORT=${CS_REPORT_DIR:-$(mktemp -d)}
mkdir -p "$REPORT"
OFFLINE_FLAG=""
[ "${CARGO_NET_OFFLINE:-}" = "true" ] && OFFLINE_FLAG="--offline"

sha_tool() {
  if command -v sha256sum >/dev/null 2>&1; then echo "sha256sum"
  elif command -v shasum >/dev/null 2>&1; then echo "shasum -a 256"
  elif command -v openssl >/dev/null 2>&1; then echo "openssl dgst -sha256 -r"
  else echo ""; fi
}
SHA=$(sha_tool)
digest_stdin() { $SHA | awk '{print $1}'; }
kv() { printf '%s\t%s\n' "$1" "$2" >> "$REPORT/env.tsv"; printf '  %-22s %s\n' "$1" "$2"; }

report_env() {
  : > "$REPORT/env.tsv"
  echo "== 环境"
  kv os "$(uname -s) $(uname -r) $(uname -m)"
  kv bash "${BASH_VERSION}"
  kv sha256 "${SHA:-MISSING}"
  kv tar "$(tar --version 2>/dev/null | head -1)"
  kv rustc "$(rustc --version 2>/dev/null || echo MISSING)"
  kv cargo "$(cargo --version 2>/dev/null || echo MISSING)"
  kv node "$(node --version 2>/dev/null || echo MISSING)"
  kv lab "$LAB"
  local base; base=$(git -C "$LAB/../.." rev-parse HEAD 2>/dev/null || echo unknown)
  kv base "$base"
  # Design: digest of the sorted per-file digests (names included), so a reviewer can compare
  # one line; the per-file list goes to design.sha256.
  local d=${CS_DESIGN_DIR:-}
  if [ -z "$d" ]; then kv design "MISSING: CS_DESIGN_DIR not set"
  elif [ ! -f "$d/17-vectors.md" ]; then kv design "MISSING: no 17-vectors.md under $d"
  else
    (cd "$d" && for f in *; do [ -f "$f" ] && printf '%s  %s\n' "$($SHA < "$f" | awk '{print $1}')" "$f"; done) > "$REPORT/design.sha256"
    kv design "$(wc -l < "$REPORT/design.sha256" | tr -d ' ') files, set=$(digest_stdin < "$REPORT/design.sha256" | cut -c1-16)"
    kv design.02-baseline "$(awk '$2=="02-baseline.md"{print substr($1,1,16)}' "$REPORT/design.sha256")"
    kv design.13-collab "$(awk '$2=="13-collaboration.md"{print substr($1,1,16)}' "$REPORT/design.sha256")"
  fi
  # DOM checks: visible either way.
  if [ -n "${CS_JSDOM:-}" ] && [ -f "${CS_JSDOM}/package.json" ]; then kv dom "enabled ($(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "$CS_JSDOM/package.json" | head -1))"
  elif [ -n "${CS_JSDOM:-}" ]; then kv dom "BROKEN: CS_JSDOM=$CS_JSDOM has no package.json"
  else kv dom "SKIP: CS_JSDOM not set (DOM checks skipped, structure-only tests still run)"; fi
  # V8: never built by default; only the explicit comparison uses it.
  if [ -n "${RUSTY_V8_ARCHIVE:-}" ] && [ -f "${RUSTY_V8_ARCHIVE}" ]; then kv v8 "archive present (not used by default suites)"
  else kv v8 "SKIP: no RUSTY_V8_ARCHIVE (V8 comparison unavailable; default build never needs it)"; fi
  local tree; if tree=$(cargo tree --workspace -e normal $OFFLINE_FLAG 2>/dev/null); then kv v8-in-default-tree "$(printf '%s\n' "$tree" | grep -c ' v8 ')"
  else kv v8-in-default-tree "unknown (cargo tree failed: cache or network missing)"; fi
  # Cargo cache: can the lockfile be resolved without the network?
  if cargo fetch --offline >/dev/null 2>&1; then kv cargo-cache "offline-ready (cargo fetch --offline ok)"
  else kv cargo-cache "NOT offline-ready: first run needs network (cargo fetch)"; fi
  if [ "${CARGO_NET_OFFLINE:-}" = "true" ]; then kv mode "offline (CARGO_NET_OFFLINE=true)"; else kv mode "network allowed (first install)"; fi
}

# The engine actually inside the built executor: ask the binary itself (stdin closed at once).
report_engine() {
  local exe="$LAB/target/debug/cs-executor"
  if [ ! -x "$exe" ]; then kv engine "not built yet (run a suite first)"; return; fi
  local line; line=$("$exe" --run-id 00000000000000000000000000000000 --build entry </dev/null 2>&1 >/dev/null | grep -o 'engine=[^ ]*' | head -1)
  kv engine "${line:-unknown} (from cs-executor itself)"
}

: > "$REPORT/suites.tsv.tmp"
row() { printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" "$5" "$6" >> "$REPORT/suites.tsv.tmp"; }
# totals from cargo/node logs: passed failed ignored
totals() {
  awk '/^test result:/{for(i=1;i<=NF;i++){if($(i)~/passed;?/)p+=$(i-1); if($(i)~/failed;?/)f+=$(i-1); if($(i)~/ignored;?/)g+=$(i-1)}}
       /^(# |ℹ )pass [0-9]+$/{p+=$NF} /^(# |ℹ )fail [0-9]+$/{f+=$NF} /^(# |ℹ )(skipped|todo) [0-9]+$/{g+=$NF}
       END{printf "%d %d %d", p, f, g}' "$1"
}

run_suite() {
  local name=$1 log="$REPORT/$1.log" code=0 why=""
  case "$name" in
    # P14-01: the workspace runs with a temp folder of its own; any directory a test leaves
    # behind there fails the suite (before, each full run left about 80 in the shared /tmp).
    default)  cmd="T=\$(mktemp -d) && TMPDIR=\$T cargo test --workspace $OFFLINE_FLAG; rc=\$?; left=\$(ls -A \$T); rm -rf \$T; if [ -n \"\$left\" ]; then echo \"LEFT BEHIND in temp: \$left\"; [ \$rc -eq 0 ] && rc=1; fi; exit \$rc";;
    ui)       cmd="(cd ui && node --test test/*.test.js)";;
    regress)  cmd="REGRESS_KEEP=$REPORT/regress bash harness/regress.sh";;
    # The boundary subset plus heavy combos, then every on_engines case of the category tests
    # rerun with J as a real child (CS_BOUNDARY=child); a missing executor fails, never falls back.
    # P13-06: cs-examples-text goes through the same on_engines path, so it is rerun too (before,
    # its 25 tests only ever ran J in process under this suite).
    child)    cmd="cargo build $OFFLINE_FLAG -p cs-harness --bin cs-executor && cargo test $OFFLINE_FLAG -p cs-harness --test boundary -- --include-ignored && CS_BOUNDARY=child CS_EXECUTOR=$LAB/target/debug/cs-executor cargo test $OFFLINE_FLAG -p cs-harness -p cs-examples-text --no-fail-fast";;
    # P7: start-commit budget and orders on a real lock, unknown commits, receipts (core and
    # the task window). Set CS_RACE_DIR to also write the race table rows.
    race)     cmd="cargo build $OFFLINE_FLAG -p cs-harness --bin cs-executor && cargo test $OFFLINE_FLAG -p cs-harness --test races && cargo test $OFFLINE_FLAG -p cs-core --test start_commit --test receipts && (cd ui && node --test test/receipts.test.js)";;
    catalog)  cmd="cargo test $OFFLINE_FLAG -p cs-catalog";;
    author)   cmd="cargo test $OFFLINE_FLAG -p cs-checks --test author_check --test ai_guide --test consistency && cargo test $OFFLINE_FLAG -p cs-harness --test paths --test author_demo --test guide_example && (cd ui && node --test test/author*.test.js test/paths.test.js)";;
    perf-smoke) cmd="CS_PERF_N=${CS_PERF_N:-20} cargo test $OFFLINE_FLAG -p cs-harness --test perf -- --ignored --nocapture --test-threads=1";;
    # P12: the bounded performance and stability set (one-page conclusion: harness/PERF.md).
    # Phase timings, mixed-sequence soak, faults with the next task, transfer cost, panel memory.
    # Raw data goes to $REPORT/perf. Every size and count is capped in the tests themselves.
    perf)     cmd="mkdir -p $REPORT/perf && CS_PERF_N=${CS_PERF_N:-20} CS_PERF_OUT=$REPORT/perf cargo test $OFFLINE_FLAG --release -p cs-harness --test perf -- --ignored --nocapture --test-threads=1 && CS_SOAK_BATCHES=${CS_SOAK_BATCHES:-4} CS_SOAK_OUT=$REPORT/perf cargo test $OFFLINE_FLAG --release -p cs-harness --test soak -- --include-ignored --nocapture --test-threads=1 && cargo test $OFFLINE_FLAG -p cs-harness --test faults -- --nocapture --test-threads=1 && cargo test $OFFLINE_FLAG --release -p cs-engine --test transfer_cost -- --include-ignored --nocapture --test-threads=1 && (cd ui && node tools/memsoak.js $REPORT/perf/memsoak.tsv 50 5 64 && node --test test/memsoak.test.js test/share.test.js)";;
    # P19: one library all day: at least 100 mixed tasks across restarts (plus the short day,
    # every kind, the interleavings and the script changes). Rows go to $REPORT/day.
    day)      cmd="mkdir -p $REPORT/day && CS_DAY_OUT=$REPORT/day cargo test $OFFLINE_FLAG -p cs-harness --test day_p19 -- --include-ignored --nocapture";;
    selftest) cmd="bash harness/checkpoint-selftest.sh";;
    *) echo "unknown suite $name" >&2; row "$name" "-" 2 0 0 "unknown suite"; return 2;;
  esac
  # Skips that must be visible, never counted as passes.
  [ -n "${CS_DESIGN_DIR:-}" ] && [ -f "${CS_DESIGN_DIR}/17-vectors.md" ] || why="CS_DESIGN_DIR missing or wrong"
  case "$name" in
    ui) command -v node >/dev/null 2>&1 || why="node missing";;
    selftest) if [ -z "${CS_SELFTEST_REPO:-}" ] || [ -z "${CS_SELFTEST_PKG:-}" ] || [ -z "${CS_SELFTEST_LABEL:-}" ]; then why="needs CS_SELFTEST_REPO, CS_SELFTEST_PKG, CS_SELFTEST_LABEL"; else cmd="$cmd \"$CS_SELFTEST_REPO\" \"$CS_SELFTEST_PKG\" \"$CS_SELFTEST_LABEL\""; why=""; fi;;
  esac
  if [ -n "$why" ]; then echo "-- $name: SKIP ($why)"; row "$name" "$cmd" SKIP "" "" "$why"; return 0; fi
  echo "-- $name: $cmd"
  local t0; t0=$(date +%s)
  # P30 X-P30-1/2: every suite gets its own temporary directory; anything left in it fails the suite.
  local tmp; tmp=$(mktemp -d)
  TMPDIR=$tmp bash -c "$cmd" > "$log" 2>&1; code=$?
  local left; left=$(ls -A "$tmp" | tr '\n' ' '); rm -rf "$tmp"
  local t1; t1=$(date +%s)
  read -r p f g <<EOF
$(totals "$log")
EOF
  if [ "$name" = selftest ]; then p=$(grep -c '^PASS' "$log"); f=$(grep -c '^FAIL' "$log"); g=0; fi
  if [ "$name" = regress ]; then why=$(tail -1 "$log"); fi
  if [ -n "$left" ]; then echo "LEFT BEHIND in temp: $left" >> "$log"; why="临时目录遗留：$left${why:+；$why}"; [ $code -eq 0 ] && code=1; fi
  echo "   exit=$code passed=$p failed=$f ignored/skipped=$g ($((t1 - t0))s)"
  row "$name" "$cmd" "$code" "$p/$f/$g" "$((t1 - t0))s" "$why"
  return $code
}

finish() {
  { printf 'suite\tcommand\texit\tpassed/failed/ignored\ttime\tnote\n'; cat "$REPORT/suites.tsv.tmp"; } > "$REPORT/suites.tsv"
  rm -f "$REPORT/suites.tsv.tmp"
  echo "== 报告：$REPORT"
  column -t -s "$(printf '\t')" "$REPORT/suites.tsv" 2>/dev/null || cat "$REPORT/suites.tsv"
}

case "${1:-}" in
  env) report_env; report_engine; rm -f "$REPORT/suites.tsv.tmp"; echo "== 报告：$REPORT";;
  list) sed -n '/^    default)/,/^    selftest)/p' "$0" | sed 's/^ *//';;
  suite)
    shift; [ $# -gt 0 ] || { echo "usage: $0 suite <name>..." >&2; exit 2; }
    report_env
    rc=0
    for s in "$@"; do run_suite "$s" || rc=1; done
    report_engine
    finish
    exit $rc;;
  *) sed -n '2,16p' "$0"; exit 2;;
esac
