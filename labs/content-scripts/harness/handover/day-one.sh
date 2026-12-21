#!/usr/bin/env bash
# P13-05: the platform engineer's first day, as one route from verification to a real
# child-process local.trim to the platform experiments.
#
#   bash harness/handover/day-one.sh route                        # print the route, run nothing
#   bash harness/handover/day-one.sh run [--manifest M] [--quick] [--out DIR]
#        runs steps 1–6 on this machine and writes DIR/day-one.tsv (step, exit code, seconds)
#   bash harness/handover/day-one.sh gate <windows|macos> --expect PKG --design DESIGN REPORT.tsv...
#        step 9: decides whether real selection write-back may be tried (cs-compare --gate).
#        P28-04: without --expect (package SHA-256) and --design (cs-compare --design-digest)
#        the gate stays closed, so results gathered for another candidate cannot sign this one.
#
# Steps 1–6 run anywhere (Linux has run them in the cloud); steps 7–9 must run on the Windows
# or macOS machine itself. Real selection write-back (step 9) is only tried after the gate is
# open on that platform AND the independent review (G-62-2) has been signed by a reviewer
# who did not implement the lab. This script cannot check that signature and never claims it.
# It installs nothing and changes no setting. Written for bash 3.2 (macOS) and Git Bash.
# Exit: 0 all run steps passed (or gate open), 1 a step failed, 2 usage, 4 gate closed.
set -u
LAB=$(cd "$(dirname "$0")/../.." && pwd)
REPO=$(cd "$LAB/../.." && pwd)
OFF=""; [ "${CARGO_NET_OFFLINE:-}" = "true" ] && OFF="--offline"

route() {
  cat <<'EOF'
步	名称	在哪跑	Linux 云端已跑	命令
1	校验交接包	任一	是（P13-02 演练，254 文件）	bash harness/checkpoint.sh verify <仓库根> <清单>
2	环境预检	任一（Windows 用 preflight.ps1）	是（P13-01，13/13 自检）	bash harness/handover/preflight.sh
3	全量测试	任一	是（每个阶段收口都全量通过，期望计数见 regress/expected.tsv）	cargo test --workspace；(cd ui && node --test)；bash harness/regress.sh
4	真实子进程 local.trim	任一	是（Linux 子进程，child 套件 233/0/12）	cargo build -p cs-harness --bin cs-executor；cargo test -p cs-harness --test process trim_basic_runs_in_a_child_process v3_local_trim_cases_match_across_the_boundary
5	同源最短例逐帧比对	任一	是（Linux 上帧摘要与 shortest/ 一致）	cargo test -p cs-harness --test probe
6	交接工具自检	任一	是（P13-03、P13-04）	cargo test -p cs-harness --test handover_probes --test compare --test probes_p28 --test compare_p28
7	平台实验 E01–E06、E11	须本机	否（云端没有选区、截图、窗口、系统权限和安装渠道）	按 harness/handover/probes/probes.tsv 逐条执行，证据按 EVIDENCE-TEMPLATE.md 填写
8	双端比对	任一（输入为两端报告）	仅合成样例（compare-samples/）	cargo run -p cs-harness --bin cs-compare -- --expect <包摘要> --design <设计摘要> windows.tsv macos.tsv
9	真实选区写回	须本机	否	先 day-one.sh gate <平台> --expect <包摘要> --design <设计摘要> 报告…（退出码 0）且 G-62-2 已由独立复核人签字，才在一次性目标文档上试真实选区 → local.trim → 条件写回
EOF
}

usage() { echo "用法：day-one.sh route | run [--manifest 清单] [--quick] [--out 目录] | gate <windows|macos> --expect 包摘要 --design 设计摘要 报告.tsv..." >&2; exit 2; }

ROWS=""; FAILED=0
step() { # number name command...
  n=$1; name=$2; shift 2
  echo "== 第 $n 步 $name" >&2
  t0=$(date +%s)
  ( cd "$LAB" && eval "$*" ) >&2
  rc=$?
  t1=$(date +%s)
  ROWS="${ROWS}$n	$name	$rc	$((t1 - t0))	$*
"
  [ $rc -eq 0 ] || FAILED=1
  return 0
}

run() {
  manifest=""; quick=0; out=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --manifest) manifest=${2:-}; shift 2;;
      --quick) quick=1; shift;;
      --out) out=${2:-}; shift 2;;
      *) usage;;
    esac
  done
  [ -n "$out" ] || out=$(mktemp -d)
  case "$out" in "$LAB"|"$LAB"/*) echo "day-one.sh: 报告目录不能放在实验层里：$out" >&2; exit 2;; esac
  mkdir -p "$out" || exit 2
  if [ -n "$manifest" ]; then
    step 1 校验交接包 "bash harness/checkpoint.sh verify '$REPO' '$manifest'"
  else
    ROWS="${ROWS}1	校验交接包	SKIP	0	未给 --manifest；恢复后请对照清单补跑
"
  fi
  step 2 环境预检 "bash harness/handover/preflight.sh '$LAB' '$out/preflight.tsv'"
  if [ $quick -eq 1 ]; then
    ROWS="${ROWS}3	全量测试	SKIP	0	--quick：未跑全量，不能算通过
"
  else
    step 3 全量测试 "cargo test $OFF --workspace && (cd ui && node --test) && bash harness/regress.sh"
  fi
  step 4 "真实子进程 local.trim" "cargo build $OFF -p cs-harness --bin cs-executor && cargo test $OFF -p cs-harness --test process -- trim_basic_runs_in_a_child_process v3_local_trim_cases_match_across_the_boundary --nocapture --test-threads=1"
  step 5 同源最短例逐帧比对 "cargo test $OFF -p cs-harness --test probe"
  step 6 交接工具自检 "cargo test $OFF -p cs-harness --test handover_probes --test compare --test probes_p28 --test compare_p28"
  {
    printf '步\t名称\t退出码\t秒\t命令或说明\n'
    printf '%s' "$ROWS"
    printf '7\t平台实验 E01–E06、E11\t未跑\t0\t须在 Windows 或 macOS 本机按 probes.tsv 执行\n'
    printf '8\t双端比对\t未跑\t0\t需要两端真实报告\n'
    printf '9\t真实选区写回\t未跑\t0\t须 gate 退出码 0 且 G-62-2 独立复核已签字\n'
  } > "$out/day-one.tsv"
  cat "$out/day-one.tsv"
  echo "报告：$out/day-one.tsv" >&2
  exit $FAILED
}

gate() {
  [ $# -ge 2 ] || usage
  plat=$1; shift
  case "$plat" in windows|macos) ;; *) usage;; esac
  ( cd "$LAB" && cargo run $OFF -q -p cs-harness --bin cs-compare -- --gate "$plat" "$@" )
  rc=$?
  case $rc in
    0) echo "第 9 步：$plat 的证据门槛已满足。另须 G-62-2 独立复核签字（本脚本无法核实），然后只在一次性目标文档上试真实写回。" >&2;;
    4) echo "第 9 步：$plat 的写回门槛未满足，不要试真实选区写回，只继续相应实验。" >&2;;
    *) echo "第 9 步：比对未通过（退出码 $rc），门槛视为未满足。" >&2; [ $rc -eq 3 ] && rc=4;;
  esac
  exit $rc
}

case "${1:-}" in
  route) route;;
  run) shift; run "$@";;
  gate) shift; gate "$@";;
  *) usage;;
esac
