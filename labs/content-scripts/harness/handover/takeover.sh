#!/usr/bin/env bash
# P13-02: two hand-over flows, both into a NEW directory; nothing existing is overwritten.
#
#   base <source-repo> <tarball> <manifest> <new-dir>
#       Fixed-base restore: clone <source-repo> (a local clone or mirror of vPaste-desktop; no
#       network is used for a local path) into <new-dir>, check out the manifest's base commit
#       (d313af5…), then put the lab in with checkpoint.sh restore (digests, clean target,
#       staging, then move).
#
#   p3 <your-p3-tree> <tarball> <manifest> <new-dir> <report-dir>
#       You already have a P3 tree in which labs/content-scripts is TRACKED (for example
#       feature/3.0.0 @ 1d38ec1). That tree is only read: its committed state is cloned into
#       <new-dir>, the candidate lab replaces labs/content-scripts in the copy, and the
#       difference is written to <report-dir> (name-status, stat, counts). Your tree's HEAD,
#       status and lab files are checked before and after; uncommitted changes in it are not
#       carried into the copy and are listed in the report.
#
# Needs bash (3.2 is enough), git, tar, gzip, awk, sed, find, sort, mktemp and a SHA-256 tool.
# Exit codes: 0 done, 1 usage, 4 refused before any change, 5 missing tool, 6 your tree changed
# during the run (should never happen; nothing here writes to it).
set -euo pipefail
export LC_ALL=C
export GIT_OPTIONAL_LOCKS=0   # status never refreshes the index of your tree
HERE=$(cd "$(dirname "$0")" && pwd); CK="$HERE/../checkpoint.sh"
LAB=labs/content-scripts
die() { local c=$1; shift; echo "$*" >&2; exit "$c"; }
need() { local miss=""; for t in "$@"; do command -v "$t" >/dev/null 2>&1 || miss="$miss $t"; done
  [ -z "$miss" ] || die 5 "缺少工具:$miss。macOS 自带这些（除 git 需 Xcode 命令行工具）；Windows 请在 Git for Windows 的 Git Bash 里运行；Linux 用发行版包管理器安装。本脚本不代装。"; }
if command -v sha256sum >/dev/null 2>&1; then sha() { sha256sum < "$1" | awk '{print $1}'; }
elif command -v shasum >/dev/null 2>&1; then sha() { shasum -a 256 < "$1" | awk '{print $1}'; }
elif command -v openssl >/dev/null 2>&1; then sha() { openssl dgst -sha256 -r < "$1" | awk '{print $1}'; }
else die 5 "缺少 SHA-256 工具：sha256sum、shasum 或 openssl 任选其一"; fi
field() { awk -v k="$1" '$1==k {print $2; exit}' "$2"; }
abs() { (cd "$(dirname "$1")" && printf '%s/%s\n' "$(pwd)" "$(basename "$1")"); }
new_dir() { # refuse an existing non-empty directory; create it otherwise
  if [ -e "$1" ] && [ -n "$(ls -A "$1" 2>/dev/null)" ]; then die 4 "$1 已存在且不为空；为避免覆盖已停止。请换一个新目录。"; fi
  mkdir -p "$1"; }
lab_digest() { (cd "$1" && { [ -d "$LAB" ] && find "$LAB" -type f ! -path '*/target/*' ! -path '*/node_modules/*' | sort | while IFS= read -r f; do printf '%s  %s\n' "$(sha "$f")" "$f"; done; } ) | { if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi; } | awk '{print $1}'; }

mode=${1:-}
case "$mode" in
base)
  [ $# -eq 5 ] || die 1 "用法: takeover.sh base <源仓库> <tarball> <manifest> <新目录>"
  need git tar gzip awk sed find sort mktemp
  src=$2; tb=$(abs "$3"); man=$(abs "$4"); dst=$5
  [ -f "$tb" ] && [ -f "$man" ] || die 4 "找不到 tarball 或 manifest"
  base=$(field base "$man"); [ -n "$base" ] || die 4 "manifest 里没有 base"
  git -C "$src" cat-file -e "$base^{commit}" 2>/dev/null || die 4 "源仓库里没有底座提交 $base；先在源仓库里取到它（git fetch 由你决定何时联网）"
  new_dir "$dst"; dst=$(cd "$dst" && pwd)
  git clone -q --no-hardlinks --no-checkout "$src" "$dst"
  git -C "$dst" -c advice.detachedHead=false checkout -q "$base"
  bash "$CK" restore "$tb" "$man" "$dst"
  echo "== 底座恢复完成：$dst（HEAD $base），实验层已按清单核对"
  ;;
p3)
  [ $# -eq 6 ] || die 1 "用法: takeover.sh p3 <你的P3树> <tarball> <manifest> <新目录> <报告目录>"
  need git tar gzip awk sed find sort mktemp
  user=$(cd "$2" && pwd); tb=$(abs "$3"); man=$(abs "$4"); dst=$5; rep=$6
  git -C "$user" rev-parse --git-dir >/dev/null 2>&1 || die 4 "$user 不是 Git 仓库"
  git -C "$user" ls-files --error-unmatch "$LAB/Cargo.toml" >/dev/null 2>&1 || die 4 "$user 里的 $LAB 没有被 Git 跟踪；这不是 P3 跟踪树，请改用 base 流程"
  [ "$(sha "$tb")" = "$(field tarball "$man")" ] || die 4 "tarball 摘要与 manifest 不符"
  case "$(abs "$dst")/" in "$user"/*) die 4 "新目录不能放在你的 P3 树里面";; esac
  new_dir "$dst"; dst=$(cd "$dst" && pwd); new_dir "$rep"; rep=$(cd "$rep" && pwd)
  # your tree, before (read only)
  u_head=$(git -C "$user" rev-parse HEAD); u_status=$(git -C "$user" -c core.quotePath=false status --porcelain --untracked-files=all); u_lab=$(lab_digest "$user")
  # the candidate, unpacked and checked in a staging folder inside the copy's parent
  stage=$(mktemp -d "$dst/.stage.XXXXXX"); trap 'rm -rf "$stage"' EXIT
  if tar -tzf "$tb" | grep -v "^$LAB/" | grep -q .; then die 4 "tarball 里有 $LAB 以外的条目，已停止"; fi
  if tar -tzf "$tb" | grep -q '\.\./'; then die 4 "tarball 里有 .. 路径，已停止"; fi
  tar -xzf "$tb" -C "$stage"
  sed -n '/^--$/,$p' "$man" | sed '1d' > "$stage/.sums"
  bash "$CK" sums "$stage" "$stage/.sums" >/dev/null || die 4 "候选文件与 manifest 摘要不符；未做任何比较"
  # the copy: your committed state only
  git clone -q --no-hardlinks "$user" "$dst/repo"
  git -C "$dst/repo" -c advice.detachedHead=false checkout -q --detach "$u_head"
  rm -rf "$dst/repo/$LAB"; mkdir -p "$dst/repo/labs"; mv "$stage/$LAB" "$dst/repo/$LAB"
  rm -rf "$stage"; trap - EXIT
  git -C "$dst/repo" add -A "$LAB"
  git -C "$dst/repo" -c core.quotePath=false diff --cached --name-status -- "$LAB" > "$rep/name-status.tsv"
  git -C "$dst/repo" -c core.quotePath=false diff --cached --stat=200 -- "$LAB" > "$rep/stat.txt"
  A=$(grep -c '^A' "$rep/name-status.tsv" || true); M=$(grep -c '^M' "$rep/name-status.tsv" || true); D=$(grep -c '^D' "$rep/name-status.tsv" || true)
  { echo "你的 P3 树	$user"; echo "HEAD	$u_head"; echo "隔离副本	$dst/repo"; echo "候选	$(field label "$man")（base $(field base "$man")，$(field files "$man") 个文件）"
    echo "新增	$A"; echo "修改	$M"; echo "删除	$D"
    if [ -n "$u_status" ]; then echo "未带入副本的本地改动	$(printf '%s\n' "$u_status" | wc -l | tr -d ' ') 项（见 local-changes.txt）"; else echo "未带入副本的本地改动	无"; fi
  } > "$rep/summary.tsv"
  printf '%s\n' "$u_status" > "$rep/local-changes.txt"
  # your tree, after
  [ "$(git -C "$user" rev-parse HEAD)" = "$u_head" ] && [ "$(git -C "$user" -c core.quotePath=false status --porcelain --untracked-files=all)" = "$u_status" ] && [ "$(lab_digest "$user")" = "$u_lab" ] \
    || die 6 "你的 P3 树在运行期间发生了变化（本脚本不写它）；请检查是否有其他程序在改它"
  echo "未改动你的 P3 树	是（HEAD、状态与实验层摘要前后一致）" >> "$rep/summary.tsv"
  cat "$rep/summary.tsv"
  echo "== 差异见 $rep；副本里的改动只暂存未提交，确认后由你自己决定如何并入"
  ;;
*) die 1 "用法: takeover.sh base|p3 …（见文件开头说明）";;
esac
