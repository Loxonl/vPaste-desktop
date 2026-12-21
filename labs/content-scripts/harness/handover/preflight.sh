#!/usr/bin/env bash
# P13-01: read-only preflight for the lab on macOS (and Linux, and Git Bash on Windows).
#   bash harness/handover/preflight.sh [lab-dir] [out.tsv]
# Checks the toolchain, the directory, digests, the dependency cache and line endings, then
# prints one row per check: id, item, status (OK / WARN / FAIL / SKIP), detail, what to do.
# It installs nothing, changes no setting and writes nothing except the optional out.tsv
# (which must not be inside the lab). Written for macOS's /bin/bash 3.2: no associative
# arrays, no mapfile, no ${x,,}. The Windows PowerShell twin is preflight.ps1 (same ids).
# Exit: 0 no FAIL, 1 at least one FAIL, 2 usage.
set -u
export LC_ALL=C
LAB=${1:-$(cd "$(dirname "$0")/../.." && pwd)}
OUT=${2:-}
case "$LAB" in /*) ;; *) LAB="$(pwd)/$LAB";; esac
# P28-02: refuse a report path inside the lab before doing anything, whatever its spelling
# (relative, with .. or through a symlink); the directory of the report must already exist.
if [ -n "$OUT" ]; then
  case "$OUT" in /*) ;; *) OUT="$(pwd)/$OUT";; esac
  ODIR=$(cd "$(dirname "$OUT")" 2>/dev/null && pwd -P) || { echo "out.tsv 的目录不存在：$(dirname "$OUT")" >&2; exit 2; }
  OUT="$ODIR/$(basename "$OUT")"
  LABP=$(cd "$LAB" 2>/dev/null && pwd -P) || LABP=$LAB
  case "$ODIR/" in "$LABP"/*) echo "out.tsv 不能写在实验目录里：$OUT" >&2; exit 2;; esac
fi
ROWS=""; FAILS=0
row() { # id item status detail hint
  ROWS="${ROWS}$1	$2	$3	$4	$5
"
  [ "$3" = FAIL ] && FAILS=$((FAILS + 1))
  return 0
}
have() { command -v "$1" >/dev/null 2>&1; }
ver_ge() { # a b: true when version a >= b (numeric dotted)
  [ "$(printf '%s\n%s\n' "$2" "$1" | sort -t. -k1,1n -k2,2n -k3,3n | head -1)" = "$2" ]
}

# ---- platform ---------------------------------------------------------------------------
UN=$(uname -s 2>/dev/null || echo unknown)
case "$UN" in
  Darwin) PLAT=macos;; Linux) PLAT=linux; grep -qi microsoft /proc/version 2>/dev/null && PLAT=wsl;;
  MINGW*|MSYS*|CYGWIN*) PLAT=windows-gitbash;; *) PLAT=unknown;;
esac
ARCH=$(uname -m 2>/dev/null || echo unknown)
case "$PLAT" in
  macos) row P00 平台 OK "macOS $(sw_vers -productVersion 2>/dev/null || echo ?) $ARCH" "";;
  linux) row P00 平台 OK "Linux $ARCH" "只算 Linux 证据，不算 Windows 或 macOS";;
  wsl) row P00 平台 WARN "WSL $ARCH" "WSL 里的结果只算 Linux 证据；Windows 实机请在原生 MSVC 下用 preflight.ps1";;
  windows-gitbash) row P00 平台 OK "Git Bash $ARCH" "cargo 测试请在原生 PowerShell 里跑 preflight.ps1 再执行";;
  *) row P00 平台 WARN "$UN $ARCH" "未知平台，以下结果仅供参考";;
esac

# ---- toolchain --------------------------------------------------------------------------
if have rustc && have cargo; then
  RV=$(rustc --version 2>/dev/null | awk '{print $2}'); HOST=$(rustc -vV 2>/dev/null | awk '/^host:/{print $2}')
  if ver_ge "$RV" 1.91.0; then row T01 "Rust 工具链" OK "rustc $RV，host $HOST" ""
  else row T01 "Rust 工具链" FAIL "rustc $RV，host $HOST" "工作区要求 rustc ≥ 1.91：rustup update stable（本脚本不代装）"; fi
  case "$PLAT:$HOST" in
    windows-gitbash:*-msvc|macos:*-apple-darwin|linux:*-linux-gnu|wsl:*-linux-gnu) ;;
    windows-gitbash:*) row T01b "目标三元组" FAIL "$HOST" "Windows 必须用 x86_64-pc-windows-msvc：rustup default stable-x86_64-pc-windows-msvc";;
  esac
else
  row T01 "Rust 工具链" FAIL "找不到 rustc 或 cargo" "安装 rustup 稳定版后重开终端；本脚本不代装"
fi
case "$PLAT" in
  macos)
    if xcrun --find clang >/dev/null 2>&1; then row T02 "C 编译器" OK "$(xcrun --find clang 2>/dev/null)" ""
    else row T02 "C 编译器" FAIL "没有 Xcode 命令行工具" "xcode-select --install（需要你本人确认安装）"; fi;;
  windows-gitbash)
    if have cl.exe || have cl; then row T02 "C 编译器" OK "cl 在 PATH 上" ""
    else row T02 "C 编译器" WARN "Git Bash 里看不到 cl" "MSVC 只在 VS 开发者终端里可见；用 preflight.ps1 检查"; fi;;
  *)
    if have cc; then row T02 "C 编译器" OK "$(cc --version 2>/dev/null | head -1)" ""
    else row T02 "C 编译器" FAIL "找不到 cc" "rusqlite 与 rquickjs 需要 C 编译器"; fi;;
esac
if have node; then
  NV=$(node --version 2>/dev/null | tr -d v)
  if ver_ge "$NV" 24.0.0; then row T03 Node OK "node $NV" ""
  else row T03 Node WARN "node $NV" "云端实跑为 24.11.1；低版本下 node --test 输出格式可能不同"; fi
else row T03 Node FAIL "找不到 node" "界面测试需要 Node 24；本脚本不代装"; fi
if [ "${BASH_VERSINFO[0]}" -ge 4 ]; then row T04 bash OK "$BASH_VERSION" ""
else row T04 bash OK "$BASH_VERSION（3.2 兼容写法）" "恢复与回归脚本未在 3.2 上实跑过；失败时改用 Homebrew bash 并在登记里写明"; fi
SHA=""
if have sha256sum; then SHA="sha256sum"; elif have shasum; then SHA="shasum -a 256"; elif have openssl; then SHA="openssl dgst -sha256 -r"; fi
if [ -n "$SHA" ]; then row T05 "摘要工具" OK "$SHA" ""; else row T05 "摘要工具" FAIL "没有 sha256sum、shasum 或 openssl" "任选其一"; fi
MISS=""; for t in git tar gzip awk sed find sort mktemp; do have "$t" || MISS="$MISS $t"; done
if [ -z "$MISS" ]; then row T06 "恢复脚本依赖" OK "git tar gzip awk sed find sort mktemp" ""
else row T06 "恢复脚本依赖" FAIL "缺少:$MISS" "checkpoint.sh 会以退出码 5 停下；先补齐这些工具"; fi
sha() { $SHA "$1" 2>/dev/null | awk '{print $1}' | tr -d '*\\'; }

# ---- directory --------------------------------------------------------------------------
if [ -f "$LAB/Cargo.toml" ] && [ -f "$LAB/Cargo.lock" ] && [ -d "$LAB/harness" ] && [ -d "$LAB/ui" ]; then
  row D01 "实验目录" OK "$LAB" ""; LABOK=1
else
  row D01 "实验目录" FAIL "$LAB 不是实验层根目录" "传入 labs/content-scripts 的路径"; LABOK=0
fi
case "$LAB" in *" "*) row D02 "路径含空格" WARN "$LAB" "已支持，但手抄命令时请给路径加引号";; *) row D02 "路径含空格" OK "无" "";; esac
if printf '%s' "$LAB" | LC_ALL=C grep -q '[^ -~]'; then row D03 "路径含非 ASCII" WARN "$LAB" "已支持；Windows 若用旧代码页终端，日志里的路径可能显示为乱码"
else row D03 "路径含非 ASCII" OK "无" ""; fi
if [ -n "${CS_DESIGN_DIR:-}" ] && [ -f "$CS_DESIGN_DIR/17-vectors.md" ]; then
  N=$(ls "$CS_DESIGN_DIR"/*.md 2>/dev/null | grep -v "/README.md$" | wc -l | tr -d ' ')
  if [ "$N" = 20 ]; then row D04 "私有设计目录" OK "$N 份" ""; else row D04 "私有设计目录" WARN "$N 份（期望 20 份，另有 README）" "核对设计附件是否完整"; fi
else
  row D04 "私有设计目录" FAIL "CS_DESIGN_DIR 未设置或不对" "export CS_DESIGN_DIR=<私有设计副本>/design"
fi

# ---- digests ----------------------------------------------------------------------------
EXP="$LAB/harness/handover/expect.tsv"
if [ -n "$SHA" ] && [ -f "$EXP" ]; then
  BAD=""; N=0
  while IFS="$(printf '\t')" read -r f want; do
    case "$f" in ""|"#"*|文件) continue;; esac
    N=$((N + 1))
    got=$(sha "$LAB/$f"); [ "$got" = "$want" ] || BAD="$BAD $f"
  done < "$EXP"
  if [ -z "$BAD" ]; then row S01 "关键文件摘要" OK "$N 个与 expect.tsv 一致" ""
  else row S01 "关键文件摘要" FAIL "不一致:$BAD" "确认手里的实验层与交付包同一版本；不要改 expect.tsv 迁就"; fi
else row S01 "关键文件摘要" SKIP "缺摘要工具或 expect.tsv" ""; fi
if [ -n "$SHA" ] && [ -n "${CS_DESIGN_SUMS:-}" ] && [ -f "${CS_DESIGN_SUMS}" ] && [ -n "${CS_DESIGN_DIR:-}" ]; then
  BAD=""; N=0
  while read -r want f; do [ -n "$f" ] || continue; N=$((N + 1)); f=${f#\*}; [ "$(sha "$CS_DESIGN_DIR/$(basename "$f")")" = "$want" ] || BAD="$BAD $(basename "$f")"; done < "$CS_DESIGN_SUMS"
  if [ "$N" = 0 ]; then row S02 "设计摘要" FAIL "清单里没有一行可用的摘要：$CS_DESIGN_SUMS" "指向交付包里的 design-files 摘要清单；空清单不能算一致"
  elif [ -z "$BAD" ]; then row S02 "设计摘要" OK "$N 份一致" ""; else row S02 "设计摘要" FAIL "不一致:$BAD" "换回交付时的设计附件"; fi
else row S02 "设计摘要" SKIP "未设置 CS_DESIGN_SUMS" "可选：指向交付包里的设计摘要清单"; fi

# ---- dependency cache (offline, locked: resolves from the local cache, writes nothing) ---
if have cargo && [ -f "$LAB/Cargo.lock" ]; then
  TREE=$( (cd "$LAB" && CARGO_NET_OFFLINE=true cargo tree --offline --locked --workspace -e normal 2>&1) ); RC=$?
  if [ $RC -eq 0 ]; then
    V8=$(printf '%s\n' "$TREE" | grep -c ' v8 ' || true)
    if [ "$V8" = 0 ]; then row C01 "依赖缓存" OK "离线解析成功，默认构建不含 V8" ""
    else row C01 "依赖缓存" FAIL "默认构建出现 v8（$V8 处）" "默认构建不应链接 V8；检查 features"; fi
  else
    row C01 "依赖缓存" FAIL "离线解析失败：$(printf '%s\n' "$TREE" | grep -m1 -i 'error' | cut -c1-120)" "首次需联网执行一次 cargo fetch --locked（由你决定何时联网）"
  fi
else row C01 "依赖缓存" SKIP "没有 cargo 或 Cargo.lock" ""; fi

# ---- line endings -----------------------------------------------------------------------
AC=$(git -C "$LAB" config --get core.autocrlf 2>/dev/null || echo unset)
case "$AC" in true) row L01 "Git 换行设置" WARN "core.autocrlf=true" "检出时会把 LF 改成 CRLF，摘要会对不上；建议在这份克隆里设为 false 后重新检出（本脚本不改）";; *) row L01 "Git 换行设置" OK "core.autocrlf=$AC" "";; esac
CR=$([ "$LABOK" = 1 ] && cd "$LAB" && find . -path ./target -prune -o -type f \( -name '*.rs' -o -name '*.js' -o -name '*.sh' -o -name '*.tsv' -o -name '*.md' -o -name '*.json' -o -name '*.toml' -o -name '*.lock' -o -name '*.html' -o -name '*.css' \) -print 2>/dev/null \
  | while IFS= read -r f; do if LC_ALL=C grep -q "$(printf '\r')" "$f" 2>/dev/null; then echo "$f"; fi; done)
if [ "$LABOK" != 1 ]; then row L02 "文件换行" SKIP "实验目录不可用" "先解决 D01"
elif [ -z "$CR" ]; then row L02 "文件换行" OK "全部 LF" ""
else row L02 "文件换行" FAIL "$(printf '%s\n' "$CR" | wc -l | tr -d ' ') 个文件含 CR，如 $(printf '%s\n' "$CR" | head -3 | tr '\n' ' ')" "CRLF 会让 bash 脚本报错、摘要不符；重新检出或换用交付包原件"; fi

# ---- report -----------------------------------------------------------------------------
HEAD="id	项目	结果	详情	怎么处理"
printf '%s\n%s' "$HEAD" "$ROWS"
if [ -n "$OUT" ]; then
  printf '%s\n%s' "$HEAD" "$ROWS" > "$OUT"
fi
echo "== $PLAT：$(printf '%s' "$ROWS" | grep -c '	FAIL	' || true) 项失败，$(printf '%s' "$ROWS" | grep -c '	WARN	' || true) 项提醒"
[ "$FAILS" -eq 0 ]
