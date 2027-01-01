#!/usr/bin/env bash
set -euo pipefail

# vPaste 3.0.0 Milestone 0 (PR4) — macOS 真机节点 #1 受限插件 WKWebView 内存与安全门禁一键实测脚本（R2 加固版）
#
# 严格遵循 Master RFC v1 D8 与 R2 复审修复要求：
# - P1-1（严禁缺测按 0 值入回归 + 严禁混用内存口径）：
#   * 开跑前显式核验 python3 可用性与单一权威采样工具权限（默认锁定 `footprint` Physical Footprint，
#     严禁静默降级到 `vmmap` 或 `ps RSS`！权限不足或缺失时直接报错并打印明确指引）；
#   * C4 50 轮或任何必测点缺失快照时一律记为 null（严禁填 0），缺任意轮次直接判 INCOMPLETE / FAIL；
# - P1-2（目录独占新建防复用/覆盖）：
#   * ProfileDir 与 OutputDir 均执行原子独占新建，目标路径已存在时直接报错拒绝，绝不覆盖已有文件或标记；
# - C3 导出同时覆盖 10.49MP (4096x2560) 与真 40MP (8000x5000) 全尺寸导出 + 5s 宿主回落；
# - 支持 `--self-test` 运行内置回归校验（验证 C4 缺测必判 INCOMPLETE/FAIL 与非空已有目录必拒绝）。

BINARY_PATH=""
PROFILE_DIR=""
OUTPUT_DIR=""
RECLAIM_MODE="destroy"
METRIC_TOOL="footprint"
IDLE_RECLAIM_SECS=30
BASELINE_SECONDS=30
ACTIVE_SECONDS=20
POST_CLOSE_WAIT=60
CYCLE_ROUNDS=50
SELF_TEST=0

usage() {
  cat <<'EOF'
Usage:
  bash scripts/measure-plugin-webview-memory-macos.sh --binary <path-to-vPaste-release-bin> [options]
  bash scripts/measure-plugin-webview-memory-macos.sh --self-test

Options:
  --binary <path>           已编译的 macOS Release vPaste 二进制路径
  --profile-dir <dir>       全新独占隔离目录（不得已存在，目录名必须以 vpaste-plugin-gate- 开头）
  --output-dir <dir>        全新独占报告输出目录（不得已存在）
  --reclaim-mode <mode>     destroy | idle-30s（默认 destroy）
  --metric-tool <tool>      单一权威内存口径：footprint（默认，推荐）| vmmap（严禁静默回退 RSS）
  --idle-reclaim-secs <n>   idle-30s 模式闲置硬回收秒数（默认 30）
  --baseline-seconds <n>    C0 基线采样时长（默认 30）
  --active-seconds <n>      C2 活跃采样时长（默认 20）
  --post-close-wait <n>     关窗残差最末观测秒数（默认 60）
  --cycle-rounds <n>        C4 连续开闭压测轮数（默认 50）
  --self-test               运行脚本内置 P1-1/P1-2 自动化回归校验（无需启动客户端）
  -h, --help                显示帮助
EOF
}

create_exclusive_dir() {
  local target_dir="$1"
  local role_name="$2"
  local required_prefix="${3:-}"
  if [[ -z "$target_dir" ]]; then
    echo "Error: ${role_name} 路径不能为空。" >&2
    return 1
  fi
  local leaf
  leaf="$(basename "$target_dir")"
  if [[ -n "$required_prefix" && "$leaf" != "${required_prefix}"* ]]; then
    echo "Error: ${role_name} 目录名必须以 '${required_prefix}' 开头以防误碰生产目录: $target_dir" >&2
    return 1
  fi
  if [[ -e "$target_dir" || -L "$target_dir" ]]; then
    echo "Error: ${role_name} 目标路径已存在（拒绝复用或覆盖已有目录/标记），请指定全新独占路径: $target_dir" >&2
    return 1
  fi
  local parent_dir
  parent_dir="$(dirname "$target_dir")"
  mkdir -p "$parent_dir"
  if ! mkdir "$target_dir" 2>/dev/null; then
    echo "Error: ${role_name} 独占创建失败（路径可能已并发存在）: $target_dir" >&2
    return 1
  fi
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY_PATH="$2"; shift 2 ;;
    --profile-dir) PROFILE_DIR="$2"; shift 2 ;;
    --output-dir) OUTPUT_DIR="$2"; shift 2 ;;
    --reclaim-mode) RECLAIM_MODE="$2"; shift 2 ;;
    --metric-tool) METRIC_TOOL="$2"; shift 2 ;;
    --idle-reclaim-secs) IDLE_RECLAIM_SECS="$2"; shift 2 ;;
    --baseline-seconds) BASELINE_SECONDS="$2"; shift 2 ;;
    --active-seconds) ACTIVE_SECONDS="$2"; shift 2 ;;
    --post-close-wait) POST_CLOSE_WAIT="$2"; shift 2 ;;
    --cycle-rounds) CYCLE_ROUNDS="$2"; shift 2 ;;
    --self-test) SELF_TEST=1; shift 1 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; usage; exit 2 ;;
  esac
done

# R3：严格仅接受 python3（移除 python fallback），并校验主版本为 3 且 >= 3.8
if ! command -v python3 >/dev/null 2>&1; then
  echo "Error: python3 (>= 3.8) is strictly required; fallback to 'python' is forbidden." >&2
  exit 2
fi
PYTHON_BIN="python3"
if ! "$PYTHON_BIN" -c 'import sys; raise SystemExit(0 if (sys.version_info.major == 3 and sys.version_info.minor >= 8) else 1)' >/dev/null 2>&1; then
  PY_VER="$("$PYTHON_BIN" --version 2>&1 || echo 'unknown')"
  echo "Error: python3 >= 3.8 is required, got: ${PY_VER}" >&2
  exit 2
fi

if [[ "$SELF_TEST" -eq 1 ]]; then
  echo "[SelfTest] 开始执行 macOS 门禁脚本 P1-1 / P1-2 自动化回归校验..."
  TMP_TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/vpaste-macos-gate-selftest-XXXXXX")"
  trap 'rm -rf "$TMP_TEST_ROOT"' EXIT

  # 1. P1-2 回归：已有非空 ProfileDir 必须拒绝且不得覆写原文件
  EXISTING_PROFILE="$TMP_TEST_ROOT/vpaste-plugin-gate-existing"
  mkdir -p "$EXISTING_PROFILE"
  printf 'keep-me\n' > "$EXISTING_PROFILE/do-not-overwrite.txt"
  if create_exclusive_dir "$EXISTING_PROFILE" "ProfileDir" "vpaste-plugin-gate-" 2>/dev/null; then
    echo "FAIL: 非空已有 ProfileDir 未被拒绝" >&2
    exit 1
  fi
  if [[ "$(cat "$EXISTING_PROFILE/do-not-overwrite.txt")" != "keep-me" ]]; then
    echo "FAIL: 原有文件内容被意外修改" >&2
    exit 1
  fi

  # 2. P1-2 回归：已有非空 OutputDir 必须拒绝
  EXISTING_OUT="$TMP_TEST_ROOT/existing-report-dir"
  mkdir -p "$EXISTING_OUT"
  printf '{}\n' > "$EXISTING_OUT/report.json"
  if create_exclusive_dir "$EXISTING_OUT" "OutputDir" "" 2>/dev/null; then
    echo "FAIL: 非空已有 OutputDir 未被拒绝" >&2
    exit 1
  fi

  # 3. P1-2 回归：全新独占目录必须成功创建
  FRESH_PROFILE="$TMP_TEST_ROOT/vpaste-plugin-gate-fresh"
  create_exclusive_dir "$FRESH_PROFILE" "ProfileDir" "vpaste-plugin-gate-"

  # 4. P1-1 回归：C4 缺失 1 轮必判 INCOMPLETE/FAIL，禁止 0 填充；50/50 有效序列正常通过
  "$PYTHON_BIN" - <<'PYTEST'
import math

def ols_slope_ci95(y_vals):
    n = len(y_vals)
    if n < 3:
        return None
    mx = (n - 1) / 2.0
    my = sum(y_vals) / n
    sxx = sum((i - mx) ** 2 for i in range(n))
    sxy = sum((i - mx) * (y_vals[i] - my) for i in range(n))
    slope = sxy / sxx if sxx > 0 else 0.0
    intercept = my - slope * mx
    sse = sum((y_vals[i] - (intercept + slope * i)) ** 2 for i in range(n))
    df = n - 2
    se = math.sqrt((sse / df) / sxx) if (df > 0 and sxx > 0) else 0.0
    t_crit = {8: 2.306004}.get(df, 1.96)
    return {
        "n": n, "df": df, "tCritical": t_crit,
        "slope": round(slope, 5), "se": round(se, 5),
        "ci95Low": round(slope - t_crit * se, 5),
        "ci95High": round(slope + t_crit * se, 5),
    }

def evaluate_c4_series(rounds, expected_rounds):
    valid = [r for r in rounds if r.get("valid") is True and r.get("deltaMiB") is not None]
    if len(rounds) != expected_rounds or len(valid) != expected_rounds:
        return {"complete": False, "status": "INCOMPLETE", "validRounds": len(valid), "missingRounds": expected_rounds - len(valid), "tailRegression": None, "pass": False}
    tail = rounds[-min(10, expected_rounds):]
    reg = ols_slope_ci95([r["deltaMiB"] for r in tail])
    passed = reg is not None and reg["slope"] <= 0.1 and reg["ci95Low"] <= 0.0
    return {"complete": True, "status": "COMPLETE", "validRounds": len(valid), "missingRounds": 0, "tailRegression": reg, "pass": passed}

bad = [{"round": i, "valid": (i != 45), "deltaMiB": (None if i == 45 else 2.0)} for i in range(1, 51)]
res_bad = evaluate_c4_series(bad, 50)
assert not res_bad["complete"] and res_bad["status"] == "INCOMPLETE" and not res_bad["pass"] and res_bad["tailRegression"] is None

good = [{"round": i, "valid": True, "deltaMiB": 2.0} for i in range(1, 51)]
res_good = evaluate_c4_series(good, 50)
assert res_good["complete"] and res_good["pass"] and res_good["validRounds"] == 50
print("[SelfTest] ALL_MACOS_SELFTESTS_PASSED (5/5)")
PYTEST
  exit 0
fi

if [[ -z "$BINARY_PATH" ]]; then
  echo "Error: --binary is required." >&2
  usage
  exit 2
fi

if [[ ! -x "$BINARY_PATH" ]]; then
  echo "Error: binary is not executable: $BINARY_PATH" >&2
  exit 2
fi

if [[ "$RECLAIM_MODE" != "destroy" && "$RECLAIM_MODE" != "idle-30s" ]]; then
  echo "Error: --reclaim-mode must be 'destroy' or 'idle-30s'." >&2
  exit 2
fi

if [[ "$METRIC_TOOL" != "footprint" && "$METRIC_TOOL" != "vmmap" ]]; then
  echo "Error: --metric-tool 仅允许单一权威物理足迹工具 'footprint' 或 'vmmap'，严禁使用 RSS。" >&2
  exit 2
fi

# P1-1：开跑前显式核验单一权威采样工具存在性与权限，严禁静默降级混用口径
if ! command -v "$METRIC_TOOL" >/dev/null 2>&1; then
  echo "Error: 所需权威内存工具 '$METRIC_TOOL' 不存在。请安装 Xcode Command Line Tools，脚本严禁静默降级到 RSS。" >&2
  exit 2
fi

if [[ "$METRIC_TOOL" == "footprint" ]]; then
  if ! footprint -p "$$" --format json >/dev/null 2>&1; then
    echo "Error: 'footprint -p \$\$ --format json' 执行失败（通常为权限不足）。请使用 sudo 或具备 task_inspect 权限的终端执行，严禁静默混用 vmmap/RSS 口径。" >&2
    exit 2
  fi
else
  if ! vmmap -summary "$$" >/dev/null 2>&1; then
    echo "Error: 'vmmap -summary \$\$' 执行失败（通常为权限不足）。请使用 sudo 或具备调试权限的终端执行，严禁静默降级到 RSS。" >&2
    exit 2
  fi
fi

RUN_STAMP="$(date -u +%Y%m%d-%H%M%S)-$$"
if [[ -z "$PROFILE_DIR" ]]; then
  PROFILE_DIR="/tmp/vpaste-plugin-gate-${RECLAIM_MODE}-${RUN_STAMP}"
fi
if [[ -z "$OUTPUT_DIR" ]]; then
  OUTPUT_DIR="/tmp/vpaste-m0-pr4-report-macos-${RECLAIM_MODE}-${RUN_STAMP}"
fi

# P1-2：严格独占新建 ProfileDir 与 OutputDir，拒绝复用或覆写已有目录
create_exclusive_dir "$PROFILE_DIR" "ProfileDir" "vpaste-plugin-gate-"
create_exclusive_dir "$OUTPUT_DIR" "OutputDir" ""
mkdir "$PROFILE_DIR/control"
printf 'vpaste-plugin-gate-v1\n' > "$PROFILE_DIR/.vpaste-plugin-gate-profile"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
GIT_SHA="$(git -C "$REPO_ROOT" rev-parse HEAD 2>/dev/null || echo 'unknown')"

echo "================================================================="
echo "vPaste 3.0.0 M0-PR4 macOS 受限 WKWebView 门禁实测 (R2)"
echo "Binary      : $BINARY_PATH"
echo "Git SHA     : $GIT_SHA"
echo "ProfileDir  : $PROFILE_DIR"
echo "OutputDir   : $OUTPUT_DIR"
echo "ReclaimMode : $RECLAIM_MODE (idle=${IDLE_RECLAIM_SECS}s)"
echo "MetricTool  : $METRIC_TOOL (单一权威 Physical Footprint，严禁 RSS 回退)"
echo "注意：开始前请关闭 Safari / Mail 等无关 WebKit 宿主，减少 XPC 共享干扰。"
echo "================================================================="

"$PYTHON_BIN" - "$BINARY_PATH" "$PROFILE_DIR" "$OUTPUT_DIR" "$RECLAIM_MODE" "$METRIC_TOOL" \
  "$IDLE_RECLAIM_SECS" "$BASELINE_SECONDS" "$ACTIVE_SECONDS" "$POST_CLOSE_WAIT" "$CYCLE_ROUNDS" "$GIT_SHA" <<'PYEOF'
import hashlib
import json
import math
import os
import platform
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone
from pathlib import Path

(
    binary_path,
    profile_dir_str,
    output_dir_str,
    reclaim_mode,
    metric_tool,
    idle_reclaim_secs_s,
    baseline_secs_s,
    active_secs_s,
    post_close_wait_s,
    cycle_rounds_s,
    git_sha,
) = sys.argv[1:12]

profile_dir = Path(profile_dir_str)
control_dir = profile_dir / "control"
output_dir = Path(output_dir_str)
idle_reclaim_secs = int(idle_reclaim_secs_s)
baseline_secs = int(baseline_secs_s)
active_secs = int(active_secs_s)
post_close_wait = int(post_close_wait_s)
cycle_rounds = int(cycle_rounds_s)

WEBKIT_ROLES = (
    ("com.apple.WebKit.WebContent", "webkit:WebContent"),
    ("com.apple.WebKit.Networking", "webkit:Networking"),
    ("com.apple.WebKit.GPU", "webkit:GPU"),
)

METRIC_DEFINITION = (
    "Physical Footprint via `footprint -p <pid> --format json` (strict single-source, no vmmap/RSS fallback)"
    if metric_tool == "footprint"
    else "Physical Footprint via `vmmap -summary <pid>` (strict single-source, no RSS fallback)"
)


def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def list_all_processes():
    out = subprocess.check_output(["ps", "-axo", "pid=,ppid=,comm="], text=True, stderr=subprocess.DEVNULL)
    procs = []
    for line in out.splitlines():
        parts = line.strip().split(None, 2)
        if len(parts) < 3:
            continue
        try:
            procs.append((int(parts[0]), int(parts[1]), parts[2]))
        except ValueError:
            continue
    return procs


def strict_physical_footprint_bytes(pid: int):
    """严格按单一锁定工具读取 Physical Footprint；失败返回 None（绝不回退其他口径或 RSS）。"""
    if metric_tool == "footprint":
        try:
            res = subprocess.run(
                ["footprint", "-p", str(pid), "--format", "json"],
                capture_output=True,
                text=True,
                timeout=3,
            )
            if res.returncode != 0 or not res.stdout.strip():
                return None
            data = json.loads(res.stdout)
            if isinstance(data, dict):
                for key in ("phys_footprint", "footprint"):
                    if key in data and isinstance(data[key], (int, float)):
                        return int(data[key])
                procs = data.get("processes") or []
                if procs and isinstance(procs[0], dict):
                    for key in ("footprint", "phys_footprint"):
                        if key in procs[0] and isinstance(procs[0][key], (int, float)):
                            return int(procs[0][key])
            return None
        except Exception:
            return None
    if metric_tool == "vmmap":
        try:
            res = subprocess.run(
                ["vmmap", "-summary", str(pid)],
                capture_output=True,
                text=True,
                timeout=3,
            )
            if res.returncode != 0:
                return None
            m = re.search(r"Physical footprint:\s+([0-9.]+)([KMG]?)", res.stdout)
            if not m:
                return None
            val = float(m.group(1))
            unit = m.group(2)
            mult = {"": 1, "K": 1024, "M": 1024**2, "G": 1024**3}.get(unit, 1)
            return int(val * mult)
        except Exception:
            return None
    raise RuntimeError(f"Unsupported metric_tool: {metric_tool}")


def snapshot_process_group(root_pid: int, baseline_webkit_pids: set):
    procs = list_all_processes()
    by_pid = {p[0]: p for p in procs}
    if root_pid not in by_pid:
        raise RuntimeError(f"受测 vPaste 进程 (PID={root_pid}) 已意外退出")

    selected = {root_pid}
    changed = True
    while changed:
        changed = False
        for pid, ppid, _ in procs:
            if ppid in selected and pid not in selected:
                selected.add(pid)
                changed = True

    for pid, _, comm in procs:
        if pid in baseline_webkit_pids or pid in selected:
            continue
        for token, _ in WEBKIT_ROLES:
            if token in comm:
                selected.add(pid)
                break

    by_role = {}
    rows = []
    host_bytes = 0
    webkit_bytes = 0
    webkit_count = 0

    for pid in sorted(selected):
        if pid not in by_pid:
            return None
        _, _, comm = by_pid[pid]
        role = "host" if pid == root_pid else "other"
        for token, rname in WEBKIT_ROLES:
            if token in comm:
                role = rname
                break
        fp = strict_physical_footprint_bytes(pid)
        if fp is None:
            # 任一进程无法通过锁定工具读出物理足迹时整帧丢弃（严禁回退 RSS）
            return None
        by_role[role] = by_role.get(role, 0) + fp
        if pid == root_pid:
            host_bytes += fp
        elif role.startswith("webkit:"):
            webkit_bytes += fp
            webkit_count += 1
        rows.append({"pid": pid, "comm": comm, "role": role, "physicalFootprintBytes": fp})

    total_bytes = sum(r["physicalFootprintBytes"] for r in rows)
    return {
        "timestampUtc": datetime.now(timezone.utc).isoformat(),
        "totalFootprintBytes": total_bytes,
        "hostFootprintBytes": host_bytes,
        "webkitFootprintBytes": webkit_bytes,
        "webkitProcessCount": webkit_count,
        "processCount": len(rows),
        "byRoleBytes": by_role,
        "processes": rows,
    }


def sample_window(root_pid: int, baseline_webkit_pids: set, duration_s: int):
    samples = []
    skipped = 0
    t0 = time.monotonic()
    while time.monotonic() - t0 < duration_s:
        snap = snapshot_process_group(root_pid, baseline_webkit_pids)
        if snap is None:
            skipped += 1
        else:
            samples.append(snap)
        rem = duration_s - (time.monotonic() - t0)
        if rem > 0:
            time.sleep(min(1.0, rem))
    return samples, skipped


def to_mib(val_bytes):
    if val_bytes is None:
        return None
    return round(val_bytes / 1048576.0, 3)


def median(vals):
    if not vals:
        return None
    s = sorted(vals)
    return float(s[(len(s) - 1) // 2])


def percentile(vals, pct: float):
    if not vals:
        return None
    s = sorted(vals)
    idx = max(0, min(len(s) - 1, math.ceil(len(s) * pct / 100.0) - 1))
    return float(s[idx])


def ols_slope_ci95(y_vals):
    n = len(y_vals)
    if n < 3:
        return None
    mx = (n - 1) / 2.0
    my = sum(y_vals) / n
    sxx = sum((i - mx) ** 2 for i in range(n))
    sxy = sum((i - mx) * (y_vals[i] - my) for i in range(n))
    slope = sxy / sxx if sxx > 0 else 0.0
    intercept = my - slope * mx
    sse = sum((y_vals[i] - (intercept + slope * i)) ** 2 for i in range(n))
    df = n - 2
    se = math.sqrt((sse / df) / sxx) if (df > 0 and sxx > 0) else 0.0
    t_table = {
        1: 12.706205, 2: 4.302653, 3: 3.182446, 4: 2.776445, 5: 2.570582,
        6: 2.446912, 7: 2.364624, 8: 2.306004, 9: 2.262157, 10: 2.228139,
    }
    t_crit = t_table.get(df, 1.96)
    return {
        "n": n,
        "df": df,
        "tCritical": t_crit,
        "slope": round(slope, 5),
        "se": round(se, 5),
        "ci95Low": round(slope - t_crit * se, 5),
        "ci95High": round(slope + t_crit * se, 5),
    }


def evaluate_c4_series(rounds, expected_rounds):
    valid_rows = [r for r in rounds if r.get("valid") is True and r.get("deltaMiB") is not None]
    valid_count = len(valid_rows)
    missing_count = max(0, expected_rounds - valid_count)
    if len(rounds) != expected_rounds or valid_count != expected_rounds:
        return {
            "complete": False,
            "status": "INCOMPLETE",
            "validRounds": valid_count,
            "missingRounds": missing_count,
            "tailRegression": None,
            "pass": False,
            "observed": f"INCOMPLETE ({valid_count}/{expected_rounds} valid rounds; {missing_count} missing; zero-fill forbidden)",
        }
    tail = rounds[-min(10, expected_rounds) :]
    reg = ols_slope_ci95([r["deltaMiB"] for r in tail])
    passed = reg is not None and reg["slope"] <= 0.1 and reg["ci95Low"] <= 0.0
    return {
        "complete": True,
        "status": "COMPLETE",
        "validRounds": valid_count,
        "missingRounds": 0,
        "tailRegression": reg,
        "pass": passed,
        "observed": f"slope={reg['slope']} MiB/轮, CI95=[{reg['ci95Low']}, {reg['ci95High']}] ({valid_count}/{expected_rounds} valid)",
    }


seq_counter = 0


def send_command(payload: dict, timeout_s: int = 30):
    global seq_counter
    seq_counter += 1
    seq = seq_counter
    payload = dict(payload)
    payload["seq"] = seq
    tmp_file = control_dir / f"command-{seq}.tmp"
    cmd_file = control_dir / "command.json"
    ack_file = control_dir / f"ack-{seq}.json"
    tmp_file.write_text(json.dumps(payload), encoding="utf-8")
    tmp_file.replace(cmd_file)
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if ack_file.exists():
            time.sleep(0.03)
            ack = json.loads(ack_file.read_text(encoding="utf-8"))
            if not ack.get("ok"):
                raise RuntimeError(f"探针指令失败 seq={seq} action={payload.get('action')}: {ack.get('error')}")
            return ack
        time.sleep(0.05)
    raise TimeoutError(f"等待探针指令回执超时 ({timeout_s}s): seq={seq} action={payload.get('action')}")


baseline_webkit_pids = {
    pid
    for pid, _, comm in list_all_processes()
    if any(tok in comm for tok, _ in WEBKIT_ROLES)
}

env = os.environ.copy()
env["VPASTE_PLUGIN_GATE_HARNESS"] = "1"
env["VPASTE_PLUGIN_GATE_PROFILE_DIR"] = str(profile_dir)
env["VPASTE_PLUGIN_GATE_RECLAIM_MODE"] = reclaim_mode
env["VPASTE_PLUGIN_GATE_IDLE_RECLAIM_SECS"] = str(idle_reclaim_secs)

proc = subprocess.Popen([binary_path], env=env)
ready_file = control_dir / "ready.json"
missing_points = []

try:
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"受测 vPaste 进程提前退出: code={proc.returncode}")
        if ready_file.exists():
            break
        time.sleep(0.1)
    if not ready_file.exists():
        raise TimeoutError("等待探针 ready.json 超时 (30s)")

    root_pid = proc.pid
    print(f"[Ready] PID={root_pid} MetricTool={metric_tool} ReclaimMode={reclaim_mode}")

    # C0: 纯原生空闲基线
    print(f"[C0] 采样纯原生空闲基线 ({baseline_secs}s @ 1Hz)...")
    send_command({"action": "ping"})
    c0_samples, c0_skipped = sample_window(root_pid, baseline_webkit_pids, baseline_secs)
    if not c0_samples:
        raise RuntimeError(f"C0 期间未能通过 {metric_tool} 采集到任何有效样本（skipped={c0_skipped}），请检查权限。")
    base_bytes = median([s["totalFootprintBytes"] for s in c0_samples])
    base_host_bytes = median([s["hostFootprintBytes"] for s in c0_samples])
    c0_max_wk = max(s["webkitProcessCount"] for s in c0_samples)
    print(f"[C0] Base Footprint Median = {to_mib(base_bytes)} MiB (MaxWebKitXPC={c0_max_wk}, samples={len(c0_samples)})")

    # C1: 无窗逻辑执行
    print("[C1] 执行无窗文本逻辑基准 (20 轮 x 64 KiB)...")
    c1_ack = send_command({"action": "run_c1_headless", "rounds": 20, "payloadBytes": 65536})
    c1_snap = snapshot_process_group(root_pid, baseline_webkit_pids)
    if c1_snap is None:
        missing_points.append("c1_snapshot")
        c1_max_wk = None
    else:
        c1_max_wk = c1_snap["webkitProcessCount"]

    # C2: 单窗声明式 16 组件
    print(f"[C2] 打开单窗声明式 16 组件并采样活跃足迹 ({active_secs}s)...")
    c2_cold = send_command({"action": "open_declarative", "slot": 0, "cardCount": 50, "textBytes": 20480})
    send_command({"action": "interact_declarative", "slot": 0, "steps": 12})
    c2_samples, _ = sample_window(root_pid, baseline_webkit_pids, active_secs)
    if not c2_samples:
        missing_points.append("c2_active_samples")
        c2_delta_p95 = None
    else:
        c2_delta_p95 = percentile([s["totalFootprintBytes"] - base_bytes for s in c2_samples], 95)

    # 零外联对抗测试 + 本机 TCP 哨兵
    print("[Security] 执行零外联对抗测试 (本机 TCP 哨兵 0 字节断言)...")
    canary_sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    canary_sock.bind(("127.0.0.1", 0))
    canary_port = canary_sock.getsockname()[1]
    canary_sock.listen(8)
    canary_sock.settimeout(0.2)
    canary_state = {"connections": 0, "bytes": 0, "stop": False}

    def canary_worker():
        while not canary_state["stop"]:
            try:
                conn, _ = canary_sock.accept()
                canary_state["connections"] += 1
                conn.settimeout(0.2)
                try:
                    data = conn.recv(4096)
                    canary_state["bytes"] += len(data)
                except Exception:
                    pass
                finally:
                    conn.close()
            except socket.timeout:
                continue
            except OSError:
                break

    t_canary = threading.Thread(target=canary_worker, daemon=True)
    t_canary.start()
    try:
        sec_ack = send_command(
            {
                "action": "run_security_adversarial",
                "slot": 0,
                "canaryHttpUrl": f"http://127.0.0.1:{canary_port}/vpaste-gate-canary",
                "canaryWsUrl": f"ws://127.0.0.1:{canary_port}/vpaste-gate-ws",
            },
            timeout_s=30,
        )
        time.sleep(0.4)
    finally:
        canary_state["stop"] = True
        canary_sock.close()
        t_canary.join(timeout=2)

    a11y_ack = send_command({"action": "run_a11y_ime_check", "slot": 0})

    # C2-3W: 3 窗并发
    print("[C2-3W] 打开第 2、3 声明式窗实测并发足迹...")
    send_command({"action": "open_declarative", "slot": 1, "cardCount": 50, "textBytes": 20480})
    send_command({"action": "interact_declarative", "slot": 1, "steps": 6})
    time.sleep(3)
    snap_2w = snapshot_process_group(root_pid, baseline_webkit_pids)
    if snap_2w is None:
        missing_points.append("c2_2w_snapshot")
        delta_2w = None
    else:
        delta_2w = snap_2w["totalFootprintBytes"] - base_bytes

    send_command({"action": "open_declarative", "slot": 2, "cardCount": 50, "textBytes": 20480})
    send_command({"action": "interact_declarative", "slot": 2, "steps": 6})
    c2_3w_samples, _ = sample_window(root_pid, baseline_webkit_pids, 12)
    if not c2_3w_samples:
        missing_points.append("c2_3w_samples")
        c2_3w_p95 = None
    else:
        c2_3w_p95 = percentile([s["totalFootprintBytes"] - base_bytes for s in c2_3w_samples], 95)
    marginal_avg = ((c2_3w_p95 - c2_delta_p95) / 2.0) if (c2_3w_p95 is not None and c2_delta_p95 is not None) else None

    # C2 关窗 0/5/15/30/60s 残差曲线
    checkpoints = sorted({cp for cp in (0, 5, 15, 30, post_close_wait) if cp <= post_close_wait})
    c2_close = send_command({"action": "close_window", "all": True})
    c2_residual = {}
    t_close = time.monotonic()
    for cp in checkpoints:
        wait = cp - (time.monotonic() - t_close)
        if wait > 0:
            time.sleep(wait)
        snap = None
        for _ in range(5):
            snap = snapshot_process_group(root_pid, baseline_webkit_pids)
            if snap is not None:
                break
            time.sleep(0.15)
        if snap is None:
            missing_points.append(f"c2_residual_t{cp}s")
        c2_residual[f"t{cp}s"] = {
            "seconds": cp,
            "valid": snap is not None,
            "deltaMiB": to_mib(snap["totalFootprintBytes"] - base_bytes) if snap else None,
            "webkitProcessCount": snap["webkitProcessCount"] if snap else None,
            "byRoleBytes": snap["byRoleBytes"] if snap else None,
        }

    # C3: 32 MiB/40MP 离线画布 + 10.49MP/40MP 双导出
    print("[C3] 打开 32 MiB/40MP 离线画布并采样活跃足迹与双档导出回落...")
    c3_open = send_command({"action": "open_canvas_c3", "width": 8000, "height": 5000, "previewMaxEdge": 2048}, timeout_s=35)
    c3_samples, _ = sample_window(root_pid, baseline_webkit_pids, 12)
    if not c3_samples:
        missing_points.append("c3_active_samples")
        c3_wk_p95 = None
        c3_total_p95 = None
    else:
        c3_wk_p95 = percentile([s["webkitFootprintBytes"] for s in c3_samples], 95)
        c3_total_p95 = percentile([s["totalFootprintBytes"] - base_bytes for s in c3_samples], 95)

    c3_export_10mp = send_command({"action": "export_canvas_c3", "width": 8000, "height": 5000, "exportWidth": 4096, "exportHeight": 2560}, timeout_s=45)
    time.sleep(5)
    c3_post_10 = snapshot_process_group(root_pid, baseline_webkit_pids)
    if c3_post_10 is None:
        missing_points.append("c3_post_export_10mp")
        c3_host_delta_5s_10mp = None
    else:
        c3_host_delta_5s_10mp = c3_post_10["hostFootprintBytes"] - base_host_bytes

    c3_export_40mp = send_command({"action": "export_canvas_c3", "width": 8000, "height": 5000}, timeout_s=90)
    time.sleep(5)
    c3_post_40 = snapshot_process_group(root_pid, baseline_webkit_pids)
    if c3_post_40 is None:
        missing_points.append("c3_post_export_40mp")
        c3_host_delta_5s_40mp = None
    else:
        c3_host_delta_5s_40mp = c3_post_40["hostFootprintBytes"] - base_host_bytes

    c3_close = send_command({"action": "close_window"})
    c3_residual = {}
    t_c3_close = time.monotonic()
    for cp in checkpoints:
        wait = cp - (time.monotonic() - t_c3_close)
        if wait > 0:
            time.sleep(wait)
        snap = None
        for _ in range(5):
            snap = snapshot_process_group(root_pid, baseline_webkit_pids)
            if snap is not None:
                break
            time.sleep(0.15)
        if snap is None:
            missing_points.append(f"c3_residual_t{cp}s")
        c3_residual[f"t{cp}s"] = {
            "seconds": cp,
            "valid": snap is not None,
            "deltaMiB": to_mib(snap["totalFootprintBytes"] - base_bytes) if snap else None,
            "webkitProcessCount": snap["webkitProcessCount"] if snap else None,
            "byRoleBytes": snap["byRoleBytes"] if snap else None,
        }

    # C4: 50 轮开闭压测（P1-1：严禁缺测填 0，必须 50/50 有效非空）
    print(f"[C4] 执行连续 {cycle_rounds} 轮开闭压测...")
    c4_rounds = []
    warm_ready = []
    for r in range(1, cycle_rounds + 1):
        oa = send_command({"action": "open_declarative", "slot": 0, "cardCount": 50, "textBytes": 20480})
        send_command({"action": "interact_declarative", "slot": 0, "steps": 4})
        send_command({"action": "close_window", "slot": 0})
        time.sleep(0.6)
        snap = None
        for _ in range(5):
            snap = snapshot_process_group(root_pid, baseline_webkit_pids)
            if snap is not None:
                break
            time.sleep(0.15)
        rms = float(oa["data"]["createToReadyMs"])
        if r >= 2:
            warm_ready.append(rms)
        if snap is None:
            missing_points.append(f"c4_round_{r}")
            c4_rounds.append(
                {
                    "round": r,
                    "valid": False,
                    "reused": bool(oa["data"]["reused"]),
                    "createToReadyMs": rms,
                    "deltaMiB": None,
                    "webkitProcessCount": None,
                }
            )
        else:
            c4_rounds.append(
                {
                    "round": r,
                    "valid": True,
                    "reused": bool(oa["data"]["reused"]),
                    "createToReadyMs": rms,
                    "deltaMiB": to_mib(snap["totalFootprintBytes"] - base_bytes),
                    "webkitProcessCount": snap["webkitProcessCount"],
                }
            )

    c4_eval = evaluate_c4_series(c4_rounds, cycle_rounds)
    warm_p50 = median(warm_ready)
    warm_p95 = percentile(warm_ready, 95)

    final_state = send_command({"action": "get_state"})
    send_command({"action": "shutdown"})
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        proc.terminate()
finally:
    if proc.poll() is None:
        proc.kill()

telemetry_src = profile_dir / "telemetry.jsonl"
if telemetry_src.exists():
    shutil.copy2(telemetry_src, output_dir / "telemetry.jsonl")

c2_res_60 = c2_residual[f"t{post_close_wait}s"]["deltaMiB"]
c3_res_60 = c3_residual[f"t{post_close_wait}s"]["deltaMiB"]
all_c2_res_valid = all(c2_residual[f"t{cp}s"]["valid"] for cp in checkpoints)
all_c3_res_valid = all(c3_residual[f"t{cp}s"]["valid"] for cp in checkpoints)
measurement_complete = (len(missing_points) == 0 and c4_eval["complete"] and all_c2_res_valid and all_c3_res_valid)

sec_page = sec_ack["data"]["page"]
zero_outbound_pass = (
    canary_state["connections"] == 0
    and canary_state["bytes"] == 0
    and bool(sec_page.get("fetchBlocked"))
    and bool(sec_page.get("xhrBlocked"))
    and bool(sec_page.get("wsBlocked"))
    and bool(sec_page.get("imgBlocked"))
    and bool(sec_page.get("windowOpenBlocked"))
    and bool(sec_page.get("tauriInvokeBlocked"))
    and sec_ack["data"]["hostCountersDelta"].get("blockedTauriInvokes", 0) >= 1
    and sec_ack["data"]["hostCountersDelta"]["rejectedBridgeMessages"] >= 1
)
a11y_pass = (
    bool(a11y_ack["data"].get("focusLoopComplete"))
    and a11y_ack["data"].get("imePrematureSubmitBlocked", 0) >= 1
    and a11y_ack["data"].get("imeCommittedSubmits", 0) >= 1
    and a11y_ack["data"].get("escCaptured", 0) >= 1
)

gates = {
    "measurement_completeness": {
        "threshold": f"All checkpoints valid + C4 {cycle_rounds}/{cycle_rounds} non-null",
        "observed": f"COMPLETE (C4 {c4_eval['validRounds']}/{cycle_rounds}, 0 missing)" if measurement_complete else f"INCOMPLETE (C4 {c4_eval['validRounds']}/{cycle_rounds}, missing: {', '.join(missing_points)})",
        "pass": measurement_complete,
    },
    "c0_zero_webview": {"threshold": "0 WebKit XPC", "observed": str(c0_max_wk), "pass": c0_max_wk == 0},
    "c1_headless_zero_webview": {
        "threshold": "0 WebKit XPC",
        "observed": str(c1_max_wk) if c1_max_wk is not None else "INCOMPLETE (snapshot missing)",
        "pass": c1_max_wk is not None and c1_max_wk == 0,
    },
    "c2_single_window_active_delta_p95": {
        "threshold": "<= 40 MiB",
        "observed": f"{to_mib(c2_delta_p95)} MiB" if c2_delta_p95 is not None else "INCOMPLETE",
        "pass": c2_delta_p95 is not None and to_mib(c2_delta_p95) <= 40.0,
    },
    "c2_warm_ready_p95": {
        "threshold": "<= 150 ms",
        "observed": f"{warm_p95} ms (P50={warm_p50} ms, Cold={c2_cold['data']['createToReadyMs']} ms)" if warm_p95 is not None else "INCOMPLETE",
        "pass": warm_p95 is not None and warm_p95 <= 150.0,
    },
    "c2_3w_total_delta_p95": {
        "threshold": "<= 90 MiB",
        "observed": f"{to_mib(c2_3w_p95)} MiB" if c2_3w_p95 is not None else "INCOMPLETE",
        "pass": c2_3w_p95 is not None and to_mib(c2_3w_p95) <= 90.0,
    },
    "c2_3w_marginal_per_window": {
        "threshold": "<= 25 MiB/窗",
        "observed": f"{to_mib(marginal_avg)} MiB/窗" if marginal_avg is not None else "INCOMPLETE",
        "pass": marginal_avg is not None and to_mib(marginal_avg) <= 25.0,
    },
    "c3_canvas_webview_p95": {
        "threshold": "<= 80 MiB",
        "observed": f"{to_mib(c3_wk_p95)} MiB (TotalDeltaP95={to_mib(c3_total_p95)} MiB)" if c3_wk_p95 is not None else "INCOMPLETE",
        "pass": c3_wk_p95 is not None and to_mib(c3_wk_p95) <= 80.0,
    },
    "c3_host_reclaim_after_export_5s": {
        "threshold": "<= +5 MiB (40MP full-res export + 5s)",
        "observed": f"40MP={to_mib(c3_host_delta_5s_40mp)} MiB (10.49MP={to_mib(c3_host_delta_5s_10mp)} MiB)" if (c3_host_delta_5s_40mp is not None and c3_host_delta_5s_10mp is not None) else "INCOMPLETE",
        "pass": c3_host_delta_5s_40mp is not None and to_mib(c3_host_delta_5s_40mp) <= 5.0,
    },
    "c2_post_close_60s_residual": {
        "threshold": "<= 10 MiB (all checkpoints valid)",
        "observed": f"{c2_res_60} MiB" if (all_c2_res_valid and c2_res_60 is not None) else "INCOMPLETE",
        "pass": all_c2_res_valid and c2_res_60 is not None and c2_res_60 <= 10.0,
    },
    "c3_post_close_60s_residual": {
        "threshold": "<= 10 MiB (all checkpoints valid)",
        "observed": f"{c3_res_60} MiB" if (all_c3_res_valid and c3_res_60 is not None) else "INCOMPLETE",
        "pass": all_c3_res_valid and c3_res_60 is not None and c3_res_60 <= 10.0,
    },
    "c4_50round_slope_and_ci95": {
        "threshold": "slope <= +0.1 MiB/轮 AND 95% CI low <= 0 (50/50 valid)",
        "observed": c4_eval["observed"],
        "pass": c4_eval["pass"],
    },
    "security_zero_outbound_and_isolation": {
        "threshold": "0 connections, 0 bytes outbound, 100% blocked (observed endpoints)",
        "observed": f"conn={canary_state['connections']}, bytes={canary_state['bytes']}, blockedNav={sec_ack['data']['hostCountersDelta']['blockedNavigations']}, blockedNewWin={sec_ack['data']['hostCountersDelta']['blockedNewWindows']}, blockedInvoke={sec_ack['data']['hostCountersDelta'].get('blockedTauriInvokes', 0)}, rejBridge={sec_ack['data']['hostCountersDelta']['rejectedBridgeMessages']}",
        "pass": zero_outbound_pass,
    },
    "a11y_keyboard_and_ime": {
        "threshold": "Synthetic X-level: focus loop 100%, IME Enter blocked during composition, Esc captured",
        "observed": f"focus={a11y_ack['data']['focusVisitedCount']}/{a11y_ack['data']['focusableCount']}, imeBlocked={a11y_ack['data']['imePrematureSubmitBlocked']}, esc={a11y_ack['data']['escCaptured']}",
        "pass": a11y_pass,
    },
}

failed = [k for k, v in gates.items() if not v["pass"]]
overall_pass = len(failed) == 0
if not measurement_complete:
    advice = f"测量数据不完整（INCOMPLETE：{', '.join(missing_points)}），禁止据此签字，请重新完整运行。"
elif overall_pass:
    advice = f"当前策略 ({reclaim_mode}) 全部 14 项预注册红线 PASS，可直接作为 macOS M2 正式基线。"
elif not gates["security_zero_outbound_and_isolation"]["pass"] or not gates["c0_zero_webview"]["pass"]:
    advice = "触发一票否决安全或日常零感红线，须先修复隔离边界后再复测。"
elif not gates["c2_post_close_60s_residual"]["pass"] or not gates["c3_post_close_60s_residual"]["pass"] or not gates["c4_50round_slope_and_ci95"]["pass"]:
    advice = "60s 残差或 50 轮斜率超标：先对比 Level 2 (--reclaim-mode idle-30s)；若仍 >10 MiB 则升级 Level 4（独立 XPC Service / Helper Process 回收）。"
else:
    advice = f"存在未通过门禁项 ({', '.join(failed)})，请按详细指标评估 D8 Level 2–4 缓解方案。"

report = {
    "schemaVersion": "m0-pr4-webview-gate-v2",
    "generatedAtUtc": datetime.now(timezone.utc).isoformat(),
    "platform": "macos",
    "os": platform.platform(),
    "arch": platform.machine(),
    "metricTool": metric_tool,
    "metricDefinition": METRIC_DEFINITION,
    "gitSha": git_sha,
    "binaryPath": binary_path,
    "binarySha256": sha256_file(binary_path),
    "reclaimMode": reclaim_mode,
    "measurementComplete": measurement_complete,
    "missingPoints": missing_points,
    "overallPass": overall_pass,
    "failedGates": failed,
    "mitigationRecommendation": advice,
    "gates": gates,
    "metrics": {
        "c0": {"baseFootprintMiB": to_mib(base_bytes), "baseHostMiB": to_mib(base_host_bytes), "maxWebKitXpc": c0_max_wk, "skippedChurn": c0_skipped},
        "c1": {"workload": c1_ack["data"], "webkitProcessCount": c1_max_wk},
        "c2": {"coldReadyMs": c2_cold["data"]["createToReadyMs"], "warmReadyP50Ms": warm_p50, "warmReadyP95Ms": warm_p95, "activeDeltaP95MiB": to_mib(c2_delta_p95), "closeAck": c2_close["data"], "residualCurve": c2_residual},
        "c2_3w": {"twoWindowDeltaMiB": to_mib(delta_2w), "threeWindowDeltaP95MiB": to_mib(c2_3w_p95), "marginalAvgMiB": to_mib(marginal_avg)},
        "c3": {
            "open": c3_open["data"],
            "webkitP95MiB": to_mib(c3_wk_p95),
            "totalDeltaP95MiB": to_mib(c3_total_p95),
            "export10Mp": c3_export_10mp["data"],
            "hostDeltaAfterExport5s10MpMiB": to_mib(c3_host_delta_5s_10mp),
            "export40Mp": c3_export_40mp["data"],
            "hostDeltaAfterExport5s40MpMiB": to_mib(c3_host_delta_5s_40mp),
            "closeAck": c3_close["data"],
            "residualCurve": c3_residual,
        },
        "c4": {"totalRounds": cycle_rounds, "validRounds": c4_eval["validRounds"], "missingRounds": c4_eval["missingRounds"], "complete": c4_eval["complete"], "tailRegression": c4_eval["tailRegression"], "rounds": c4_rounds},
        "security": {"canaryConnections": canary_state["connections"], "canaryBytes": canary_state["bytes"], "adversarial": sec_ack["data"]},
        "a11yIme": a11y_ack["data"],
        "finalHostState": final_state["data"],
    },
}

(output_dir / "report.json").write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")

md = [
    "# vPaste 3.0.0 M0-PR4 macOS Release 受限 WKWebView 门禁实测报告 (R2)",
    "",
    f"- **生成时间 (UTC)**：{report['generatedAtUtc']}",
    f"- **系统 / 架构**：{report['os']} ({report['arch']})",
    f"- **单一权威口径**：`{metric_tool}` — {METRIC_DEFINITION}",
    f"- **Git SHA**：`{git_sha}`",
    f"- **回收策略**：`{reclaim_mode}`",
    f"- **采样完整性**：**{'COMPLETE' if measurement_complete else 'INCOMPLETE'}**",
    f"- **总判定**：**{'PASS' if overall_pass else 'FAIL'}**",
    f"- **D8 缓解建议**：{advice}",
    "",
    "| 门禁项 | 预注册红线 | 实测观测值 | 判定 |",
    "| :--- | :--- | :--- | :---: |",
]
for k, g in gates.items():
    md.append(f"| `{k}` | {g['threshold']} | {g['observed']} | **{'PASS' if g['pass'] else 'FAIL'}** |")
(output_dir / "report.md").write_text("\n".join(md) + "\n", encoding="utf-8")

print("=================================================================")
print(f"macOS 实测完成！完整性: {'COMPLETE' if measurement_complete else 'INCOMPLETE'} | 总判定: {'PASS' if overall_pass else 'FAIL (' + ', '.join(failed) + ')'}")
print(f"JSON 报告 : {output_dir / 'report.json'}")
print(f"MD 报告   : {output_dir / 'report.md'}")
print(f"缓解建议  : {advice}")
print("=================================================================")
PYEOF
