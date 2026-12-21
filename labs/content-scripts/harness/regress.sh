#!/usr/bin/env bash
# Work order 60: one command that reruns everything and compares it with the recorded baseline.
#   harness/regress.sh                     -> default build (QuickJS-NG only): run, compare, self-test
#   harness/regress.sh --with-v8           -> also the explicit V8 comparison backend: every harness
#                                             case on both engines, identical frames, full baseline
#   add --update to either -> rewrite regress/baseline.tsv and regress/expected.tsv (the default
#                             mode keeps the -v8 baseline lines and the cargo-v8 count as they are)
# Steps: full cargo test; ui npm test; fresh evidence into a temp dir (harness replay 26/30–34,
# errata 60, catalog 50, interface 44/52 and the journey 61); compare states and digests with the baseline; check
# that deliberate changes to simulated results are caught; compare test totals. Offline except
# that --with-v8 needs the V8 prebuilt library (RUSTY_V8_ARCHIVE or a download; see DEPENDENCIES).
# The default mode never builds, downloads or links V8 (decision 2026-12-15).
# Set REGRESS_KEEP=<dir> to keep the fresh evidence and logs there.
set -euo pipefail
cd "$(dirname "$0")/.."
LAB=$(pwd)
update=0; v8=0
for a in "$@"; do case "$a" in --update) update=1;; --with-v8) v8=1;; *) echo "unknown option $a" >&2; exit 2;; esac; done
# The tests read the private design package outside the repository (RERUN.md, review F-05).
design=${CS_DESIGN_DIR:-}
[ -n "$design" ] || { echo "CS_DESIGN_DIR is not set: point it at the private design copy (handoff/design, see RERUN.md)" >&2; exit 2; }
[ -f "$design/17-vectors.md" ] || { echo "design package not found at $design: restore handoff/design and set CS_DESIGN_DIR (see RERUN.md)" >&2; exit 2; }
export CS_DESIGN_DIR="$design"
feat=(); mode=default; ckey=cargo
[ $v8 = 1 ] && { feat=(--features cs-harness/v8,cs-engine/v8); mode=with-v8; ckey=cargo-v8; }
work=${REGRESS_KEEP:-$(mktemp -d)}; mkdir -p "$work/evidence"
# X-P30-1b: temporary libraries of this run stay inside $work (kept or removed with it).
mkdir -p "$work/tmp"; export TMPDIR="$work/tmp"
ev="$work/evidence"
fail=0
say() { printf '%s\n' "$*"; }
say "模式：$mode"
# The baseline this mode compares with: the default mode leaves out the V8 evidence.
base="$work/baseline.tsv"
if [ $v8 = 1 ]; then cp regress/baseline.tsv "$base"; else awk -F'\t' 'NR==1 || $1 !~ /-v8\.json$/' regress/baseline.tsv > "$base"; fi

say "== 1/6 Rust 全量测试"
cargo test --workspace "${feat[@]}" > "$work/cargo.log" 2>&1 || fail=1
read -r cp cf < <(cargo run -q -p cs-regress -- totals "$work/cargo.log")
say "通过 $cp，失败 $cf"

say "== 2/6 界面测试"
(cd ui && NODE_DISABLE_COMPILE_CACHE=1 npm test > "$work/ui.log" 2>&1) || fail=1
read -r up uf < <(cargo run -q -p cs-regress -- totals "$work/ui.log")
say "通过 $up，失败 $uf"

say "== 3/6 重新生成证据到 $ev"
CS_EVIDENCE_DIR="$ev" cargo test -q -p cs-harness -p cs-examples-text "${feat[@]}" > "$work/ev-harness.log" 2>&1 || fail=1
CS_EVIDENCE_DIR="$ev" cargo test -q -p cs-core > "$work/ev-core.log" 2>&1 || fail=1
CS_EVIDENCE_DIR="$ev" cargo test -q -p cs-catalog --test review library_ui > "$work/ev-catalog.log" 2>&1 || fail=1
(cd ui && node tools/snapshot.js "$ev" 44 '!library-' > /dev/null && node tools/snapshot.js "$ev" 52 library- > /dev/null \
  && node tools/keylog.js "$work/kl.tsv" && grep -v '^library-' "$work/kl.tsv" > "$ev/44-keyboard.tsv" \
  && { head -1 "$work/kl.tsv"; grep '^library-' "$work/kl.tsv"; } > "$ev/52-keyboard.tsv" \
  && CS_EVIDENCE_DIR="$ev" node --test test/journey.test.js test/flows.test.js > "$work/ev-journey.log" 2>&1) || fail=1
rm -f "$ev"/26-large-*

if [ $update = 1 ]; then
  cargo run -q -p cs-regress -- snapshot "$ev" "$work/new.tsv"
  if [ $v8 = 1 ]; then cp "$work/new.tsv" regress/baseline.tsv
  else { cat "$work/new.tsv"; awk -F'\t' 'NR>1 && $1 ~ /-v8\.json$/' regress/baseline.tsv; } | { read -r h; echo "$h"; LC_ALL=C sort; } > "$work/merged.tsv"; cp "$work/merged.tsv" regress/baseline.tsv; fi
  cp regress/baseline.tsv "$base"; [ $v8 = 1 ] || awk -F'\t' 'NR==1 || $1 !~ /-v8\.json$/' regress/baseline.tsv > "$base"
  old_v8=$(awk -F'\t' '$1=="cargo-v8"{print $2}' regress/expected.tsv 2>/dev/null); old_c=$(awk -F'\t' '$1=="cargo"{print $2}' regress/expected.tsv 2>/dev/null)
  if [ $v8 = 1 ]; then printf 'cargo\t%s\ncargo-v8\t%s\nui\t%s\n' "$old_c" "$cp" "$up"; else printf 'cargo\t%s\ncargo-v8\t%s\nui\t%s\n' "$cp" "${old_v8:-}" "$up"; fi > regress/expected.tsv
  say "已更新基线与期望计数"
fi

say "== 4/6 对照基线（状态与摘要）"
cargo run -q -p cs-regress -- compare "$base" "$ev" | tee "$work/compare.txt" | tail -n 12 || fail=1
[ "${PIPESTATUS[0]}" = 0 ] || fail=1

say "== 5/6 故意改动模拟结果，必须全部被发现"
cargo run -q -p cs-regress -- selftest "$base" "$ev" | tee "$work/selftest.txt" || fail=1
[ "${PIPESTATUS[0]}" = 0 ] || fail=1

say "== 6/6 测试计数"
want_c=$(awk -F'\t' -v k="$ckey" '$1==k{print $2}' regress/expected.tsv); want_u=$(awk -F'\t' '$1=="ui"{print $2}' regress/expected.tsv)
say "Rust 期望 $want_c 实际 $cp 失败 $cf；界面 期望 $want_u 实际 $up 失败 $uf"
{ [ "$cp" = "$want_c" ] && [ "$cf" = 0 ] && [ "$up" = "$want_u" ] && [ "$uf" = 0 ]; } || fail=1

[ -z "${REGRESS_KEEP:-}" ] && rm -rf "$work"
if [ $fail = 0 ]; then say "结论：全部一致"; else say "结论：有不一致，见上"; exit 1; fi
