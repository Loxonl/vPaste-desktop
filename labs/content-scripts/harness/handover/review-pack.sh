#!/usr/bin/env bash
# P13-06: build the independent reviewer's pack (read-only inputs, copyable commands, affected
# files, baseline differences, key counterexamples, cases that still only run J in process,
# and the list of what is not verified).
#
#   bash harness/handover/review-pack.sh <out-dir> [--p4 <tree with labs/content-scripts>] [--no-run]
#
# The lab's sources are only read (git runs with GIT_OPTIONAL_LOCKS=0). Without --no-run the
# script runs the cs-harness and cs-examples-text tests once with CS_BOUNDARY=child and
# CS_EXEC_LOG, which builds into the lab's target/ like any cargo test, to find the cases
# that never cross the child boundary. The pack never contains a signature: SIGNOFF-TEMPLATE.md
# is blank and the implementer must not fill it (G-62-2).
# Exit: 0 pack written, 1 a check failed (listed in REVIEW-PACK.md), 2 usage.
set -u
export LC_ALL=C GIT_OPTIONAL_LOCKS=0
LAB=$(cd "$(dirname "$0")/../.." && pwd)
REPO=$(cd "$LAB/../.." && pwd)
HO=$LAB/harness/handover
OFF=""; [ "${CARGO_NET_OFFLINE:-}" = "true" ] && OFF="--offline"
usage() { echo "用法：review-pack.sh <输出目录> [--p4 <含 labs/content-scripts 的目录>] [--no-run]" >&2; exit 2; }
[ $# -ge 1 ] || usage
OUT=$1; shift
P4=""; RUN=1
while [ $# -gt 0 ]; do
  case "$1" in --p4) P4=${2:-}; shift 2;; --no-run) RUN=0; shift;; *) usage;; esac
done
case "$OUT" in /*) ;; *) OUT="$(pwd)/$OUT";; esac
case "$OUT" in "$LAB"|"$LAB"/*) echo "review-pack.sh: 输出目录不能放在实验层里" >&2; exit 2;; esac
if [ -e "$OUT" ] && [ -n "$(ls -A "$OUT" 2>/dev/null)" ]; then echo "review-pack.sh: 输出目录已存在且非空：$OUT" >&2; exit 2; fi
mkdir -p "$OUT" || exit 2
if command -v sha256sum >/dev/null 2>&1; then SHA="sha256sum"; else SHA="shasum -a 256"; fi
PROBLEMS=""
problem() { PROBLEMS="${PROBLEMS}- $1
"; }

# Files of the lab that a reviewer reads (no build output, no installed packages).
lab_files() { (cd "$1" && find . -type f ! -path './target/*' ! -path '*/node_modules/*' | sed 's#^\./##' | sort); }
kind() {
  case "$1" in
    */tests/*|ui/test/*|regress/*) echo 测试;;
    *.sh|*.ps1|ui/tools/*) echo 脚本;;
    *.md) echo 文档;;
    *.rs|*.js|*/Cargo.toml|Cargo.toml|Cargo.lock|*/package.json) echo 源码;;
    *) echo 数据;;
  esac
}

# ---- 1 inputs ------------------------------------------------------------------------------
LIST=$(lab_files "$LAB")
AGG=$(cd "$LAB" && printf '%s\n' "$LIST" | while IFS= read -r f; do $SHA "$f"; done | $SHA | cut -c1-64)
{
  printf '项\t值\n'
  printf '仓库基线\t%s\n' "$(git -C "$REPO" rev-parse HEAD 2>/dev/null || echo 未知)"
  printf '实验层文件数\t%s\n' "$(printf '%s\n' "$LIST" | grep -c .)"
  printf '实验层逐文件摘要的摘要\t%s\n' "$AGG"
  printf 'Cargo.lock\t%s\n' "$($SHA "$LAB/Cargo.lock" | cut -c1-64)"
  printf '工具链\t%s；%s；node %s\n' "$(rustc --version 2>/dev/null || echo 无 rustc)" "$(cargo --version 2>/dev/null || echo 无 cargo)" "$(node --version 2>/dev/null || echo 无)"
  if [ -n "${CS_DESIGN_DIR:-}" ] && [ -d "$CS_DESIGN_DIR" ]; then
    printf '设计目录摘要\t%s（%s 个文件）\n' "$(cd "$CS_DESIGN_DIR" && find . -type f | sort | while IFS= read -r f; do $SHA "$f"; done | $SHA | cut -c1-64)" "$(find "$CS_DESIGN_DIR" -type f | grep -c .)"
  else
    printf '设计目录摘要\t未设置 CS_DESIGN_DIR\n'
  fi
  sed 1d "$LAB/harness/platform/probe/identity.tsv" | sed 's/^/接口身份：/'
} > "$OUT/inputs.tsv"

# ---- 2 commands ----------------------------------------------------------------------------
cat > "$OUT/commands.md" <<'EOF'
# 可复制命令（在实验层根目录 labs/content-scripts 执行）

只读复核不改代码和基线。以下命令只会在 target/ 下生成构建产物。

```
bash harness/checkpoint.sh verify <仓库根> <清单>
bash harness/handover/preflight.sh
cargo test --workspace
(cd ui && node --test)
bash harness/regress.sh
bash harness/cs-entry.sh suite default ui catalog child author race
cargo test -p cs-harness --test faults -- --test-threads=1
cargo test -p cs-harness --test handover_probes --test compare --test probes_p28 --test compare_p28
bash harness/handover/preflight-selftest.sh
bash harness/handover/day-one.sh route
bash harness/handover/day-one.sh gate windows harness/handover/compare-samples/windows.tsv   # 期望退出码 4（未指定 --expect/--design，P28-04 起门槛不开）
```

查找仍只在进程内运行 J 的用例（与 inprocess.tsv 同法）：

```
cargo build -p cs-harness --bin cs-executor
CS_BOUNDARY=child CS_EXECUTOR=$PWD/target/debug/cs-executor CS_EXEC_LOG=/tmp/exec-log cargo test -p cs-harness -p cs-examples-text
```

每行 `test<TAB>mode<TAB>binary` 记录一次宿主与执行器的配对；某个测试的 inProcess 次数多于 childProcess 次数，就有用例只在进程内跑。
EOF

# ---- 3 affected files and 4 baseline differences ---------------------------------------------
if [ -n "$P4" ]; then
  if [ -d "$P4/labs/content-scripts" ]; then P4LAB=$P4/labs/content-scripts; elif [ -d "$P4/harness" ]; then P4LAB=$P4; else P4LAB=""; fi
  if [ -z "$P4LAB" ]; then
    problem "--p4 $P4 里找不到 labs/content-scripts"
  else
    OLD=$(lab_files "$P4LAB")
    {
      printf '状态\t路径\t类别\n'
      printf '%s\n' "$LIST" > "$OUT/.new"; printf '%s\n' "$OLD" > "$OUT/.old"
      comm -13 "$OUT/.old" "$OUT/.new" | while IFS= read -r f; do [ -n "$f" ] && printf '新增\t%s\t%s\n' "$f" "$(kind "$f")"; done
      comm -23 "$OUT/.old" "$OUT/.new" | while IFS= read -r f; do [ -n "$f" ] && printf '删除\t%s\t%s\n' "$f" "$(kind "$f")"; done
      comm -12 "$OUT/.old" "$OUT/.new" | while IFS= read -r f; do
        [ -n "$f" ] && ! cmp -s "$P4LAB/$f" "$LAB/$f" && printf '修改\t%s\t%s\n' "$f" "$(kind "$f")"
      done
      rm -f "$OUT/.new" "$OUT/.old"
    } > "$OUT/files.tsv"
    {
      for f in regress/expected.tsv regress/baseline.tsv; do
        echo "== $f（P4 → 现在）"
        diff -u "$P4LAB/$f" "$LAB/$f" | sed 1,2d || true
      done
      echo "== harness/platform/probe/identity.tsv（P4 → 现在）"
      diff -u "$P4LAB/harness/platform/probe/identity.tsv" "$LAB/harness/platform/probe/identity.tsv" | sed 1,2d || true
    } > "$OUT/baseline-diff.txt"
  fi
else
  printf '状态\t路径\t类别\n（未给 --p4，未比较）\n' > "$OUT/files.tsv"
  echo "未给 --p4，未比较基线" > "$OUT/baseline-diff.txt"
fi

# ---- 5 key counterexamples (each must still exist) ------------------------------------------
{
  printf '文件\t测试\t反例\t为什么重点看\t存在\n'
  sed 1d "$HO/review/counterexamples.tsv" | while IFS="$(printf '\t')" read -r file test what why; do
    st=缺失
    if [ -f "$LAB/$file" ]; then
      case "$file" in
        *.rs) grep -q "fn $test(" "$LAB/$file" && st=存在;;
        *) grep -qF "\"$test\"" "$LAB/$file" && st=存在;;
      esac
    fi
    printf '%s\t%s\t%s\t%s\t%s\n' "$file" "$test" "$what" "$why" "$st"
  done
} > "$OUT/counterexamples.tsv"
n=$(grep -c '	缺失$' "$OUT/counterexamples.tsv")
[ "$n" -eq 0 ] || problem "重点反例有 $n 条找不到对应测试"

# ---- 6 cases that still only run J in process -----------------------------------------------
if [ $RUN -eq 1 ]; then
  LOG=$(mktemp -d)
  ( cd "$LAB" && cargo build $OFF -q -p cs-harness --bin cs-executor && \
    CS_BOUNDARY=child CS_EXECUTOR="$LAB/target/debug/cs-executor" CS_EXEC_LOG="$LOG" \
    cargo test $OFF -q -p cs-harness -p cs-examples-text --no-fail-fast ) > "$OUT/inprocess-run.log" 2>&1
  rc=$?
  [ $rc -eq 0 ] || problem "子进程模式测试退出码 $rc，见 inprocess-run.log"
  cat "$LOG"/*.tsv 2>/dev/null | grep -v "^test	mode" > "$OUT/.exec"
  {
    printf '测试程序\t测试\t进程内次数\t子进程次数\t为什么只在进程内\n'
    awk -F'\t' '{k=$3"\t"$1; if ($2=="inProcess") i[k]++; else c[k]++; a[k]=1}
      END {for (k in a) if (i[k]+0 > c[k]+0) print k"\t"i[k]+0"\t"c[k]+0}' "$OUT/.exec" | sort |
    while IFS="$(printf '\t')" read -r bin test ni nc; do
      why=$(awk -F'\t' -v b="$bin" -v t="$test" '$1==b && $2==t {print $3}' "$HO/review/inprocess-reasons.tsv")
      [ -n "$why" ] || why=未说明
      printf '%s\t%s\t%s\t%s\t%s\n' "$bin" "$test" "$ni" "$nc" "$why"
    done
  } > "$OUT/inprocess.tsv"
  # (the loop above runs in a subshell, so problems are counted from the file afterwards)
  for t in $(awk -F'\t' 'NR > 1 && $5 == "未说明" {print $1 "::" $2}' "$OUT/inprocess.tsv"); do problem "$t 只在进程内运行且没有说明"; done
  printf '宿主与执行器配对\t%s（进程内 %s，子进程 %s），涉及测试 %s 个\n' "$(grep -c . "$OUT/.exec")" \
    "$(grep -c '	inProcess	' "$OUT/.exec")" "$(grep -c '	childProcess	' "$OUT/.exec")" \
    "$(cut -f1,3 "$OUT/.exec" | sort -u | grep -c .)" >> "$OUT/inputs.tsv"
  rm -rf "$LOG" "$OUT/.exec"
else
  printf '测试程序\t测试\t进程内次数\t子进程次数\t为什么只在进程内\n（--no-run，未运行）\n' > "$OUT/inprocess.tsv"
fi

# ---- 7 not verified --------------------------------------------------------------------------
{
  cat "$HO/review/unverified.tsv"
  for f in checklist.tsv e04-four-cells.tsv; do
    printf '平台\t%s\t%s 项，其中“未验证” %s 项\t须本机\n' "$f" "$(sed 1d "$LAB/harness/platform/probe/$f" | grep -c .)" "$(grep -c '未验证$' "$LAB/harness/platform/probe/$f")"
  done
} > "$OUT/unverified.tsv"
cp "$HO/review/SIGNOFF-TEMPLATE.md" "$OUT/"

# ---- index -----------------------------------------------------------------------------------
{
  echo "# 独立复核包"
  echo
  echo "生成：$(date -u +%Y-%m-%dT%H:%M:%SZ)。本包由实现方生成，只是复核材料，不是复核结论。G-62-2 只能由负责人指定、未参与实现的复核人签字，见 SIGNOFF-TEMPLATE.md。"
  echo
  echo "| 文件 | 内容 |"
  echo "|---|---|"
  echo "| inputs.tsv | 只读输入的身份：仓库基线、实验层摘要、Cargo.lock、工具链、设计目录、接口身份 |"
  echo "| commands.md | 可复制命令 |"
  echo "| files.tsv | 相对 P4 的受影响文件（新增 $(grep -c '^新增' "$OUT/files.tsv")，修改 $(grep -c '^修改' "$OUT/files.tsv")，删除 $(grep -c '^删除' "$OUT/files.tsv")），按源码、测试、脚本、文档、数据分类 |"
  echo "| baseline-diff.txt | 回归基线、期望计数与接口身份相对 P4 的差异 |"
  echo "| counterexamples.tsv | 重点反例 $(sed 1d "$OUT/counterexamples.tsv" | grep -c .) 条及其测试是否存在 |"
  echo "| inprocess.tsv | 子进程模式下仍只在进程内运行 J 的测试 $(sed 1d "$OUT/inprocess.tsv" | grep -c '	')个及原因 |"
  echo "| unverified.tsv | 未验证清单 |"
  echo "| SIGNOFF-TEMPLATE.md | 空白签字页，实现方不得填写 |"
  echo
  if [ -n "$PROBLEMS" ]; then echo "## 生成时发现的问题"; echo; printf '%s' "$PROBLEMS"; else echo "生成时没有发现问题。"; fi
} > "$OUT/REVIEW-PACK.md"
(cd "$OUT" && for f in $(ls | sort); do [ -f "$f" ] && [ "$f" != pack.sha256 ] && $SHA "$f"; done > pack.sha256)
cat "$OUT/REVIEW-PACK.md"
[ -z "$PROBLEMS" ]
