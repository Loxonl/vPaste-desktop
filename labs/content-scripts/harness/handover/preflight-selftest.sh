#!/usr/bin/env bash
# P13-01 / P28-02 self-test (Linux): runs preflight.sh on the real lab and on throwaway copies that have
# a path with spaces and Chinese, a CRLF file, a changed key file, missing tools, an empty
# dependency cache and no design folder. Checks each problem is reported with a hint, the
# lab is byte-for-byte unchanged afterwards, and preflight.ps1 has the same check ids and
# runs no write command (it cannot be run here: no Windows in the cloud).
#   bash harness/handover/preflight-selftest.sh [out-dir]
set -u
export LC_ALL=C
HERE=$(cd "$(dirname "$0")" && pwd); LAB=$(cd "$HERE/../.." && pwd)
OUT=${1:-$(mktemp -d)}; mkdir -p "$OUT"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
PASS=0; FAIL=0
check() { if [ "$2" = 0 ]; then PASS=$((PASS + 1)); echo "PASS $1"; else FAIL=$((FAIL + 1)); echo "FAIL $1"; fi; }
status() { awk -F'\t' -v id="$1" '$1==id {print $3}' "$2"; }
hint() { awk -F'\t' -v id="$1" '$1==id {print $5}' "$2"; }
tree_sum() { (cd "$1" && find . -path ./target -prune -o -type f -print | sort | while IFS= read -r f; do sha256sum "$f"; done) | sha256sum | cut -d' ' -f1; }
BEFORE=$(tree_sum "$LAB")

# 1 the lab as it is
bash "$HERE/preflight.sh" "$LAB" > "$OUT/1-lab.tsv" 2>&1; rc=$?
check "1 实验目录本身：无失败（exit $rc）" $([ $rc = 0 ] && echo 0 || echo 1)

# a copy without build output, under a path with spaces and Chinese
DST="$T/含 空格 与中文/content-scripts"; mkdir -p "$DST"
(cd "$LAB" && tar --exclude=./target -cf - .) | (cd "$DST" && tar -xf -)
bash "$HERE/preflight.sh" "$DST" > "$OUT/2-path.tsv" 2>&1; rc=$?
check "2 路径含空格与中文：两项提醒、仍无失败" $([ $rc = 0 ] && [ "$(status D02 "$OUT/2-path.tsv")" = WARN ] && [ "$(status D03 "$OUT/2-path.tsv")" = WARN ] && [ "$(status C01 "$OUT/2-path.tsv")" = OK ] && echo 0 || echo 1)

# 3 a CRLF script and 4 a changed key file
printf 'echo hi\r\n' > "$DST/harness/crlf-probe.sh"
bash "$HERE/preflight.sh" "$DST" > "$OUT/3-crlf.tsv" 2>&1; rc=$?
check "3 含 CRLF 的文件：L02 失败并给出处理办法" $([ $rc = 1 ] && [ "$(status L02 "$OUT/3-crlf.tsv")" = FAIL ] && grep -q crlf-probe.sh "$OUT/3-crlf.tsv" && [ -n "$(hint L02 "$OUT/3-crlf.tsv")" ] && echo 0 || echo 1)
rm "$DST/harness/crlf-probe.sh"; printf '\n' >> "$DST/Cargo.toml"
bash "$HERE/preflight.sh" "$DST" > "$OUT/4-digest.tsv" 2>&1; rc=$?
check "4 关键文件被改：S01 失败并点名 Cargo.toml" $([ $rc = 1 ] && [ "$(status S01 "$OUT/4-digest.tsv")" = FAIL ] && grep -q 'S01.*Cargo.toml' "$OUT/4-digest.tsv" && echo 0 || echo 1)

# 5 missing tools: a PATH with the basic tools only (no cargo, rustc, node, cc)
mkdir -p "$T/bin"; for t in bash sh env uname sort head tr awk sed grep find wc cut sha256sum git tar gzip mktemp printf cat dirname basename ls; do p=$(command -v $t) && ln -s "$p" "$T/bin/$t"; done
env -i HOME="$HOME" PATH="$T/bin" CS_DESIGN_DIR="${CS_DESIGN_DIR:-}" bash "$HERE/preflight.sh" "$LAB" > "$OUT/5-tools.tsv" 2>&1; rc=$?
check "5 缺工具：Rust、C 编译器、Node 失败并各有提示" $([ $rc = 1 ] && [ "$(status T01 "$OUT/5-tools.tsv")" = FAIL ] && [ "$(status T02 "$OUT/5-tools.tsv")" = FAIL ] && [ "$(status T03 "$OUT/5-tools.tsv")" = FAIL ] && [ -n "$(hint T03 "$OUT/5-tools.tsv")" ] && echo 0 || echo 1)

# 6 an empty dependency cache
mkdir -p "$T/cargo-empty"; cp -r "${CARGO_HOME:-$HOME/.cargo}/bin" "$T/cargo-empty/" 2>/dev/null
CARGO_HOME="$T/cargo-empty" bash "$HERE/preflight.sh" "$LAB" > "$OUT/6-cache.tsv" 2>&1; rc=$?
check "6 依赖缓存为空：C01 失败并提示首次联网 fetch" $([ $rc = 1 ] && [ "$(status C01 "$OUT/6-cache.tsv")" = FAIL ] && hint C01 "$OUT/6-cache.tsv" | grep -q 'cargo fetch' && echo 0 || echo 1)

# 7 no design folder
env -u CS_DESIGN_DIR bash "$HERE/preflight.sh" "$LAB" > "$OUT/7-design.tsv" 2>&1; rc=$?
check "7 没设私有设计目录：D04 失败并给出设置方法" $([ $rc = 1 ] && [ "$(status D04 "$OUT/7-design.tsv")" = FAIL ] && hint D04 "$OUT/7-design.tsv" | grep -q CS_DESIGN_DIR && echo 0 || echo 1)

# 8 read-only: the lab is unchanged, and a report inside the lab is refused
bash "$HERE/preflight.sh" "$LAB" "$LAB/report.tsv" > /dev/null 2>&1; rc=$?
check "8a 报告写进实验目录被拒（exit 2）" $([ $rc = 2 ] && [ ! -e "$LAB/report.tsv" ] && echo 0 || echo 1)
AFTER=$(tree_sum "$LAB")
check "8b 实验目录逐字节未变（$BEFORE）" $([ "$BEFORE" = "$AFTER" ] && echo 0 || echo 1)

# 9 the Windows twin: same ids, UTF-8 BOM, no write command outside quoted hints
PS="$HERE/preflight.ps1"
ids_sh=$(grep -o 'row [A-Z][0-9]*[a-z]*' "$HERE/preflight.sh" | awk '{print $2}' | sort -u | tr '\n' ' ')
ids_ps=$(grep -o 'Row "[A-Z][0-9]*[a-z]*"' "$PS" | tr -d '"' | awk '{print $2}' | sort -u | tr '\n' ' ')
check "9a 两个脚本的检查项相同（$ids_sh）" $([ "$ids_sh" = "$ids_ps" ] && echo 0 || echo 1)
check "9b preflight.ps1 带 UTF-8 BOM（Windows PowerShell 5.1 才能读对中文）" $([ "$(head -c 3 "$PS" | od -An -tx1 | tr -d ' ')" = efbbbf ] && echo 0 || echo 1)
WRITES=$(sed -e "s/\"[^\"]*\"//g" -e "s/'[^']*'//g" "$PS" | grep -nE 'Set-Content|Add-Content|Out-File|Remove-Item|New-Item|Copy-Item|Move-Item|Set-ItemProperty|Install-|Start-Process|Invoke-WebRequest|& rustup|& npm|config --global|config core|git config [^-]' | grep -v '^[0-9]*:#' || true)
check "9c preflight.ps1 不执行写入或安装命令" $([ -z "$WRITES" ] && echo 0 || { echo "$WRITES"; echo 1; })
WRITES=$(sed -e "s/\"[^\"]*\"//g" "$HERE/preflight.sh" | grep -nE '\brm |\bmv |\bcp |rustup (update|default|install)|npm |git config [^-]|xcode-select|>>' | grep -v '^[0-9]*:#' || true)
check "9d preflight.sh 不执行写入或安装命令" $([ -z "$WRITES" ] && echo 0 || { echo "$WRITES"; echo 1; })

# 10–17 (P28-02): report path spellings, design digests, environment variables, a missing lab
# and a digest tool other than sha256sum. Each case uses a path with spaces and Chinese.
NOCARGO="$T/bin"   # PATH without cargo, rustc, node and cc: the cache check is skipped
( cd "$LAB" && env -i HOME="$HOME" PATH="$NOCARGO" bash "$HERE/preflight.sh" "$LAB" rel-report.tsv > /dev/null 2>&1 ); rc=$?
check "10 相对路径的报告指向实验目录：拒绝（exit 2）且没写文件" $([ $rc = 2 ] && [ ! -e "$LAB/rel-report.tsv" ] && echo 0 || echo 1)
ln -s "$LAB/harness" "$T/链接 到实验"
env -i HOME="$HOME" PATH="$NOCARGO" bash "$HERE/preflight.sh" "$LAB" "$T/链接 到实验/r.tsv" > /dev/null 2>&1; rc=$?
check "11 经符号链接指向实验目录：拒绝且没写文件" $([ $rc = 2 ] && [ ! -e "$LAB/harness/r.tsv" ] && echo 0 || echo 1)
env -i HOME="$HOME" PATH="$NOCARGO" bash "$HERE/preflight.sh" "$LAB" "$T/没有这个目录/r.tsv" > /dev/null 2>&1; rc=$?
check "12 报告目录不存在：exit 2，不代建目录" $([ $rc = 2 ] && [ ! -e "$T/没有这个目录" ] && echo 0 || echo 1)
env -i HOME="$HOME" PATH="$NOCARGO" bash "$HERE/preflight.sh" "$LAB" "$T/含 空格 与中文/报告 1.tsv" > /dev/null 2>&1; rc=$?
check "13 报告写到含空格与中文的外部路径：照常写出" $([ -s "$T/含 空格 与中文/报告 1.tsv" ] && head -1 "$T/含 空格 与中文/报告 1.tsv" | grep -q '^id' && echo 0 || echo 1)
DD="$T/设计 副本/design"; mkdir -p "$DD"
for f in 01-甲.md "02-乙 说明.md" 17-vectors.md; do printf '合成设计文件 %s\n' "$f" > "$DD/$f"; done
(cd "$DD" && sha256sum *.md) > "$T/设计 摘要.sha256"
env -i HOME="$HOME" PATH="$NOCARGO" CS_DESIGN_DIR="$DD" CS_DESIGN_SUMS="$T/设计 摘要.sha256" bash "$HERE/preflight.sh" "$LAB" > "$OUT/14-design-ok.tsv" 2>&1
check "14 设计目录与清单都在含空格与中文的路径、文件名含空格：S02 一致" $([ "$(status S02 "$OUT/14-design-ok.tsv")" = OK ] && grep -q 'S02.*3 份一致' "$OUT/14-design-ok.tsv" && echo 0 || echo 1)
printf '改了一个字\n' >> "$DD/02-乙 说明.md"
env -i HOME="$HOME" PATH="$NOCARGO" CS_DESIGN_DIR="$DD" CS_DESIGN_SUMS="$T/设计 摘要.sha256" bash "$HERE/preflight.sh" "$LAB" > "$OUT/15-design-bad.tsv" 2>&1; rc=$?
check "15 设计文件被改：S02 失败并点名该文件" $([ $rc = 1 ] && [ "$(status S02 "$OUT/15-design-bad.tsv")" = FAIL ] && grep -q 'S02.*02-乙 说明.md' "$OUT/15-design-bad.tsv" && echo 0 || echo 1)
: > "$T/空清单.sha256"
env -i HOME="$HOME" PATH="$NOCARGO" CS_DESIGN_DIR="$DD" CS_DESIGN_SUMS="$T/空清单.sha256" bash "$HERE/preflight.sh" "$LAB" > "$OUT/16-design-empty.tsv" 2>&1; rc=$?
check "16 设计摘要清单为空：S02 失败，不能算一致" $([ $rc = 1 ] && [ "$(status S02 "$OUT/16-design-empty.tsv")" = FAIL ] && echo 0 || echo 1)
env -i HOME="$HOME" PATH="$NOCARGO" bash "$HERE/preflight.sh" "$T/不存在 的目录" > "$OUT/17-nolab.tsv" 2>&1; rc=$?
check "17 实验目录不存在：D01 失败，换行检查跳过而不是报全部 LF" $([ $rc = 1 ] && [ "$(status D01 "$OUT/17-nolab.tsv")" = FAIL ] && [ "$(status L02 "$OUT/17-nolab.tsv")" = SKIP ] && echo 0 || echo 1)
if command -v openssl >/dev/null 2>&1; then
  mkdir -p "$T/bin-ossl"; for f in "$T"/bin/*; do [ "$(basename "$f")" = sha256sum ] || ln -s "$(readlink "$f")" "$T/bin-ossl/$(basename "$f")"; done; ln -s "$(command -v openssl)" "$T/bin-ossl/openssl"
  env -i HOME="$HOME" PATH="$T/bin-ossl" bash "$HERE/preflight.sh" "$LAB" > "$OUT/18-openssl.tsv" 2>&1
  check "18 没有 sha256sum、只有 openssl：T05 用 openssl，S01 仍逐个核对" $(grep -q 'T05.*openssl' "$OUT/18-openssl.tsv" && [ "$(status S01 "$OUT/18-openssl.tsv")" = OK ] && echo 0 || echo 1)
else echo "SKIP 18 本机没有 openssl"; fi
AFTER2=$(tree_sum "$LAB")
check "19 以上各项之后实验目录仍逐字节未变" $([ "$BEFORE" = "$AFTER2" ] && echo 0 || echo 1)

echo "== 自检：$PASS 通过，$FAIL 失败（报告在 $OUT）"
[ "$FAIL" = 0 ]
