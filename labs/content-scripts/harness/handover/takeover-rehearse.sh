#!/usr/bin/env bash
# P13-02 rehearsal (Linux, throwaway directories only): both flows of takeover.sh under a path
# with spaces and Chinese, plus the refusals. "Your P3 tree" is simulated by a fresh clone at
# the P3 commit with an uncommitted edit and an untracked file; it must be byte-for-byte the
# same afterwards, .git included.
#   bash harness/handover/takeover-rehearse.sh <source-repo> <tarball> <manifest> <p3-commit> [out-dir]
set -u
export LC_ALL=C
HERE=$(cd "$(dirname "$0")" && pwd); T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
SRC=$1; TB=$2; MAN=$3; P3=$4; OUT=${5:-$T/out}; mkdir -p "$OUT"
R="$T/演练 目录"; mkdir -p "$R"
PASS=0; FAIL=0
check() { if [ "$2" = 0 ]; then PASS=$((PASS + 1)); echo "PASS $1"; else FAIL=$((FAIL + 1)); echo "FAIL $1"; fi; }
dirsum() { (cd "$1" && find . -type f | sort | while IFS= read -r f; do sha256sum "$f"; done) | sha256sum | cut -d' ' -f1; }

bash "$HERE/takeover.sh" base "$SRC" "$TB" "$MAN" "$R/底座 恢复" > "$OUT/1-base.log" 2>&1; rc=$?
check "1 底座恢复到含空格与中文的新目录" $([ $rc = 0 ] && [ -f "$R/底座 恢复/labs/content-scripts/Cargo.lock" ] && echo 0 || echo 1)
bash "$R/底座 恢复/labs/content-scripts/harness/handover/preflight.sh" "$R/底座 恢复/labs/content-scripts" > "$OUT/1b-preflight.tsv" 2>&1; rc=$?
check "1b 恢复出的实验层通过预检（含摘要与离线依赖）" $([ $rc = 0 ] && echo 0 || echo 1)
bash "$HERE/takeover.sh" base "$SRC" "$TB" "$MAN" "$R/底座 恢复" > "$OUT/2-again.log" 2>&1; rc=$?
check "2 同一目录再恢复一次被拒（不覆盖）" $([ $rc = 4 ] && grep -q '不为空' "$OUT/2-again.log" && echo 0 || echo 1)
cp "$TB" "$T/bad.tar.gz"; printf 'x' >> "$T/bad.tar.gz"
bash "$HERE/takeover.sh" base "$SRC" "$T/bad.tar.gz" "$MAN" "$R/坏包" > "$OUT/3-bad.log" 2>&1; rc=$?
check "3 包被改过：恢复前拒绝，目标里没有实验层" $([ $rc = 4 ] && [ ! -e "$R/坏包/labs/content-scripts" ] && echo 0 || echo 1)
mkdir -p "$T/bin"; for t in bash sh env sed awk sort find mktemp tar gzip sha256sum cat dirname basename ls mkdir; do ln -s "$(command -v $t)" "$T/bin/$t"; done
env -i HOME="$HOME" PATH="$T/bin" bash "$HERE/takeover.sh" base "$SRC" "$TB" "$MAN" "$R/缺工具" > "$OUT/4-tools.log" 2>&1; rc=$?
check "4 缺 git：退出码 5，并说明各平台从哪里取得" $([ $rc = 5 ] && grep -q 'git' "$OUT/4-tools.log" && grep -q 'Git Bash' "$OUT/4-tools.log" && echo 0 || echo 1)

U="$R/用户 P3 树"; git clone -q --no-hardlinks "$SRC" "$U"; git -C "$U" -c advice.detachedHead=false checkout -q "$P3"
printf '\n// 本地未提交的改动\n' >> "$U/labs/content-scripts/RERUN.md"; printf 'scratch\n' > "$U/labs/content-scripts/本地草稿.txt"
U_BEFORE=$(dirsum "$U")
bash "$HERE/takeover.sh" p3 "$U" "$TB" "$MAN" "$R/P3 比对/副本" "$R/P3 比对/报告" > "$OUT/5-p3.log" 2>&1; rc=$?
cp -r "$R/P3 比对/报告" "$OUT/5-p3-report" 2>/dev/null
check "5 P3 跟踪树：在新副本里比对并写出差异与本地改动清单" $([ $rc = 0 ] && [ -s "$R/P3 比对/报告/name-status.tsv" ] && grep -q '本地草稿' "$R/P3 比对/报告/local-changes.txt" && echo 0 || echo 1)
check "5b 你的 P3 树逐字节未变（含 .git）" $([ "$(dirsum "$U")" = "$U_BEFORE" ] && echo 0 || echo 1)
check "5c 副本里不含你的未提交改动" $([ ! -e "$R/P3 比对/副本/repo/labs/content-scripts/本地草稿.txt" ] && echo 0 || echo 1)
bash "$HERE/takeover.sh" p3 "$R/底座 恢复" "$TB" "$MAN" "$R/非P3" "$R/非P3报告" > "$OUT/6-notp3.log" 2>&1; rc=$?
check "6 实验层未被跟踪的树：拒绝并指向 base 流程" $([ $rc = 4 ] && grep -q 'base 流程' "$OUT/6-notp3.log" && echo 0 || echo 1)
bash "$HERE/takeover.sh" p3 "$U" "$TB" "$MAN" "$U/里面" "$R/报告2" > "$OUT/7-inside.log" 2>&1; rc=$?
check "7 新目录放在你的 P3 树里面：拒绝" $([ $rc = 4 ] && [ ! -e "$U/里面" ] && [ "$(dirsum "$U")" = "$U_BEFORE" ] && echo 0 || echo 1)
echo "== 演练：$PASS 通过，$FAIL 失败（日志在 $OUT）"
[ "$FAIL" = 0 ]
