#!/usr/bin/env bash
set -euo pipefail

# vPaste 3.0.0 Milestone 0 (PR4) — macOS 真机节点 #1 受限插件 WKWebView 内存与安全门禁一键实测脚本（R6 加固版）
#
# 严格遵循 Master RFC v1 D8 与红队复审加固要求：
# - P1-1（严禁缺测按 0 值入回归 + 严禁混用内存口径）：
#   * 开跑前显式核验 python3 (>=3.8，严禁 python fallback)、单一权威采样工具权限（footprint/vmmap，严禁 RSS）与 top Mach Port 采集；
#   * C4 50 轮或任何必测点缺失快照、或窗口存在 invalid/skipped 时一律记为 null（严禁填 0），直接判 INCOMPLETE / FAIL；
# - P1-2（目录独占新建防复用/覆盖）：
#   * ProfileDir 与 OutputDir 均执行原子独占新建，目标路径已存在时直接报错拒绝，绝不覆盖已有文件或标记；
# - P1-macOS（精确归属 + Mach Port 单一口径 + 16 项门禁对齐）：
#   * 按 vPaste PID 树 / PGID / launchctl responsible pid / profile_dir 标识精确归属本应用 WebKit XPC，
#     无法按本应用唯一归属的全局共享 XPC（如系统共享 com.apple.WebKit.Networking）单独列报，绝不混算；
#   * 使用 `top -l 1 -stats pid,ports` 单一口径采集 Mach Ports（拿不到记 null 绝不伪造 0），收紧严格单调递增判据；
# - P1-统计严谨化：
#   * 偶数样本中位数严格取中间两数平均；逐帧保存绝对时间戳（timestampUtc/timestampUnixMs）与原始字节数；
#   * C4 第 50 轮关闭后等待自然回收周期采集 0/5/15/30/60s 残差曲线；
# - 退出码语义（默认严格 fail-closed）：
#   * 0 = 全部 16 项门禁 PASS（或显式传入 --allow-active-baseline-fail 且仅活跃期 3 项内存基座超标）；
#   * 1 = 存在门禁 FAIL；
#   * 2 = 参数 / 工具 / 权限 / 目录前置校验失败；
#   * 3 = 采样不完整（INCOMPLETE）。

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
ALLOW_ACTIVE_BASELINE_FAIL=0

usage() {
  cat <<'EOF'
Usage:
  bash scripts/measure-plugin-webview-memory-macos.sh --binary <path-to-vPaste-release-bin> [options]
  bash scripts/measure-plugin-webview-memory-macos.sh --self-test

Options:
  --binary <path>               已编译的 macOS Release vPaste 二进制路径
  --profile-dir <dir>           全新独占隔离目录（不得已存在，目录名必须以 vpaste-plugin-gate- 开头）
  --output-dir <dir>            全新独占报告输出目录（不得已存在）
  --reclaim-mode <mode>         destroy | idle-30s（默认 destroy）
  --metric-tool <tool>          单一权威内存口径：footprint（默认，推荐）| vmmap（严禁静默回退 RSS）
  --idle-reclaim-secs <n>       idle-30s 模式闲置硬回收秒数（默认 30）
  --baseline-seconds <n>        C0 基线采样时长（默认 30）
  --active-seconds <n>          C2 活跃采样时长（默认 20）
  --post-close-wait <n>         关窗残差最末观测秒数（默认 60）
  --cycle-rounds <n>            C4 连续开闭压测轮数（默认 50）
  --allow-active-baseline-fail  仅当活跃期 3 项内存基座门禁超标且采样完整时允许返回 0（安全/残差/斜率/Mach Port/不完整仍强制非零退出）
  --self-test                   运行脚本内置 P1 自动化回归校验（无需启动客户端）
  -h, --help                    显示帮助

Exit codes (fail-closed by default):
  0  全部 16 项门禁 PASS（或带 --allow-active-baseline-fail 且仅活跃基座 3 项 FAIL）
  1  门禁 FAIL
  2  参数、依赖工具、权限或独占目录前置校验失败
  3  采样不完整（INCOMPLETE）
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
    --allow-active-baseline-fail) ALLOW_ACTIVE_BASELINE_FAIL=1; shift 1 ;;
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

run_python_engine() {
  "$PYTHON_BIN" - "$@" <<'PYEOF'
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

WEBKIT_ROLES = (
    ("com.apple.WebKit.WebContent", "webkit:WebContent"),
    ("com.apple.WebKit.Networking", "webkit:Networking"),
    ("com.apple.WebKit.GPU", "webkit:GPU"),
)

ACTIVE_BASELINE_GATES = {
    "c2_single_window_active_delta_p95",
    "c2_3w_total_delta_p95",
    "c3_canvas_webview_p95",
}


def to_mib(val_bytes):
    if val_bytes is None:
        return None
    return round(val_bytes / 1048576.0, 3)


def median(vals):
    if not vals:
        return None
    s = sorted(vals)
    n = len(s)
    if n % 2 == 1:
        return float(s[n // 2])
    return (float(s[n // 2 - 1]) + float(s[n // 2])) / 2.0


def percentile(vals, pct: float):
    if not vals:
        return None
    s = sorted(vals)
    if pct <= 0:
        return float(s[0])
    if pct >= 100:
        return float(s[-1])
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


def evaluate_resource_trend(y_vals):
    """收紧句柄/Mach Port 判据：严禁严格单调递增，且要求末 10 轮斜率 <= 0 或 95% CI 下界 <= 0。"""
    if not y_vals or len(y_vals) < 3:
        return {
            "pass": False,
            "strictlyIncreasing": False,
            "slope": None,
            "ci95Low": None,
            "ci95High": None,
        }
    strictly_inc = all(y_vals[i] > y_vals[i - 1] for i in range(1, len(y_vals)))
    reg = ols_slope_ci95(y_vals)
    passed = (
        (not strictly_inc)
        and reg is not None
        and (reg["slope"] <= 0.0 or reg["ci95Low"] <= 0.0)
    )
    return {
        "pass": passed,
        "strictlyIncreasing": strictly_inc,
        "slope": reg["slope"] if reg else None,
        "ci95Low": reg["ci95Low"] if reg else None,
        "ci95High": reg["ci95High"] if reg else None,
    }


def evaluate_window_samples(values, invalid_count: int, skipped_count: int, min_valid_samples: int = 1):
    """fail-closed 窗口评估：任一无效/跳过样本或有效样本不足一律判 INCOMPLETE，严禁靠残余样本算 P95。"""
    valid_count = len(values) if values else 0
    if invalid_count > 0 or skipped_count > 0 or valid_count < min_valid_samples:
        return {
            "complete": False,
            "status": "INCOMPLETE",
            "validCount": valid_count,
            "invalidCount": invalid_count,
            "skippedChurn": skipped_count,
            "minValidSamples": min_valid_samples,
            "median": None,
            "p95": None,
        }
    return {
        "complete": True,
        "status": "COMPLETE",
        "validCount": valid_count,
        "invalidCount": 0,
        "skippedChurn": 0,
        "minValidSamples": min_valid_samples,
        "median": median(values),
        "p95": percentile(values, 95),
    }


def resolve_c0_baseline(total_bytes_list, host_bytes_list, invalid_count: int, skipped_count: int, min_valid_samples: int = 1):
    total_eval = evaluate_window_samples(total_bytes_list, invalid_count, skipped_count, min_valid_samples)
    host_eval = evaluate_window_samples(host_bytes_list, invalid_count, skipped_count, min_valid_samples)
    if not total_eval["complete"] or not host_eval["complete"]:
        return {
            "complete": False,
            "status": "INCOMPLETE",
            "baseBytes": None,
            "baseHostBytes": None,
            "totalEval": total_eval,
            "hostEval": host_eval,
        }
    return {
        "complete": True,
        "status": "COMPLETE",
        "baseBytes": total_eval["median"],
        "baseHostBytes": host_eval["median"],
        "totalEval": total_eval,
        "hostEval": host_eval,
    }


def evaluate_delta_window(observed_bytes, baseline_bytes, invalid_count: int, skipped_count: int, min_valid_samples: int = 1):
    if baseline_bytes is None:
        return {
            "complete": False,
            "status": "INCOMPLETE",
            "reason": "c0_baseline_incomplete",
            "validCount": len(observed_bytes) if observed_bytes else 0,
            "invalidCount": invalid_count,
            "skippedChurn": skipped_count,
            "minValidSamples": min_valid_samples,
            "median": None,
            "p95": None,
        }
    deltas = [float(v) - float(baseline_bytes) for v in observed_bytes]
    return evaluate_window_samples(deltas, invalid_count, skipped_count, min_valid_samples)


def evaluate_c4_series(rounds, expected_rounds: int):
    valid_rows = [
        r
        for r in rounds
        if r.get("valid") is True
        and r.get("deltaMiB") is not None
        and r.get("machPorts") is not None
    ]
    valid_count = len(valid_rows)
    missing_count = max(0, expected_rounds - valid_count)
    if len(rounds) != expected_rounds or valid_count != expected_rounds:
        msg = f"INCOMPLETE ({valid_count}/{expected_rounds} valid rounds; {missing_count} missing; zero-fill forbidden)"
        return {
            "complete": False,
            "status": "INCOMPLETE",
            "validRounds": valid_count,
            "missingRounds": missing_count,
            "tailRegression": None,
            "machPortsTrend": None,
            "slopeGatePass": False,
            "machPortsGatePass": False,
            "slopeObserved": msg,
            "machPortsObserved": msg,
        }
    tail = rounds[-min(10, expected_rounds):]
    reg = ols_slope_ci95([float(r["deltaMiB"]) for r in tail])
    ports_trend = evaluate_resource_trend([float(r["machPorts"]) for r in tail])
    slope_pass = reg is not None and reg["slope"] <= 0.1 and reg["ci95Low"] <= 0.0
    ports_pass = bool(ports_trend["pass"])
    return {
        "complete": True,
        "status": "COMPLETE",
        "validRounds": valid_count,
        "missingRounds": 0,
        "tailRegression": reg,
        "machPortsTrend": ports_trend,
        "slopeGatePass": slope_pass,
        "machPortsGatePass": ports_pass,
        "slopeObserved": f"slope={reg['slope']} MiB/轮, CI95=[{reg['ci95Low']}, {reg['ci95High']}] ({valid_count}/{expected_rounds} valid)",
        "machPortsObserved": f"machPorts(slope={ports_trend['slope']},ciLow={ports_trend['ci95Low']},strictInc={ports_trend['strictlyIncreasing']}) ({valid_count}/{expected_rounds} valid)",
    }


def classify_webkit_processes(procs, root_pid: int, root_pgid: int, baseline_webkit_pids: set, responsible_pid_map: dict, profile_dir_token: str):
    """
    精确归属 vPaste 进程组，彻底消除“全机新增 WebKit 无差别归属”污染：
    - attributed：命中 PID 子孙树、同 PGID、launchctl responsible pid == root_pid 或命令行含 profile_dir；
    - unattributed_shared_webkit：非基线新出现的 WebKit XPC 但无法唯一归属本应用（如系统共享 Networking 或其他应用 WebKit），
      单独列报而不混入 vPaste 内存计数。
    """
    by_pid = {p["pid"]: p for p in procs}
    if root_pid not in by_pid:
        raise RuntimeError(f"受测 vPaste 进程 (PID={root_pid}) 已意外退出")

    attributed = {root_pid: "root"}

    # 1. 递归归集子孙进程树
    changed = True
    while changed:
        changed = False
        for p in procs:
            pid = p["pid"]
            if p["ppid"] in attributed and pid not in attributed:
                attributed[pid] = "process_tree"
                changed = True

    # 2. 同进程组（PGID）
    if root_pgid > 0:
        for p in procs:
            pid = p["pid"]
            if pid not in attributed and p["pgid"] == root_pgid:
                attributed[pid] = "process_group"

    # 3. 候选 WebKit XPC：仅当明确命中 profile_dir 或 launchctl responsible_pid == root_pid 时归属，否则归入未归属共享列表
    unattributed_shared = []
    for p in procs:
        pid = p["pid"]
        if pid in attributed or pid in baseline_webkit_pids:
            continue
        comm = p["comm"]
        args = p.get("args", "")
        role = None
        for token, rname in WEBKIT_ROLES:
            if token in comm or token in args:
                role = rname
                break
        if role is None:
            continue
        resp_pid = responsible_pid_map.get(pid)
        if profile_dir_token and profile_dir_token in args:
            attributed[pid] = "profile_arg"
        elif resp_pid == root_pid:
            attributed[pid] = "responsible_pid"
        else:
            unattributed_shared.append({
                "pid": pid,
                "ppid": p["ppid"],
                "pgid": p["pgid"],
                "responsiblePid": resp_pid,
                "comm": comm,
                "role": role,
                "note": "未命中 vPaste PID 树/PGID/responsible_pid/profile_dir，单独列报不计入 vPaste 私有内存",
            })

    return attributed, unattributed_shared


def parse_top_ports_output(stdout_text: str, expected_pids):
    """解析 `top -l 1 -stats pid,ports -pid ...` 输出；缺失或不可解析的 PID 一律返回 None（绝不伪造 0）。"""
    parsed = {}
    for line in stdout_text.splitlines():
        m = re.match(r"^\s*(\d+)\s+(\d+)[+\-]?\s*$", line)
        if m:
            parsed[int(m.group(1))] = int(m.group(2))
    result = {}
    for pid in expected_pids:
        result[pid] = parsed.get(pid, None)
    return result


def resolve_gate_exit_code(measurement_complete: bool, failed_gates, allow_active_baseline_fail: bool) -> int:
    if not measurement_complete:
        return 3
    if not failed_gates:
        return 0
    if allow_active_baseline_fail:
        non_active = [g for g in failed_gates if g not in ACTIVE_BASELINE_GATES]
        if not non_active:
            return 0
    return 1


def run_self_tests():
    # 1. 偶数/奇数中位数校验
    assert median([40.0, 10.0, 30.0, 20.0]) == 25.0, "偶数样本中位数必须取中间两数平均"
    assert median([30.0, 10.0, 20.0]) == 20.0, "奇数样本中位数错误"

    # 2. WebKit 精确归属分类校验（防全机新增误归属）
    mock_procs = [
        {"pid": 100, "ppid": 1, "pgid": 100, "comm": "vPaste", "args": "/tmp/vPaste"},
        {"pid": 101, "ppid": 100, "pgid": 100, "comm": "com.apple.WebKit.WebContent", "args": "WebContent"},
        {"pid": 102, "ppid": 1, "pgid": 102, "comm": "com.apple.WebKit.GPU", "args": "GPU"},
        {"pid": 103, "ppid": 1, "pgid": 103, "comm": "com.apple.WebKit.Networking", "args": "Networking"},
        {"pid": 200, "ppid": 1, "pgid": 200, "comm": "com.apple.WebKit.WebContent", "args": "Safari WebContent"},
    ]
    resp_map = {102: 100, 103: None, 200: 9999}
    attr, unattr = classify_webkit_processes(mock_procs, 100, 100, set(), resp_map, "/tmp/vpaste-plugin-gate-test")
    assert set(attr.keys()) == {100, 101, 102}, f"归属集合错误: {attr}"
    assert attr[101] == "process_tree" and attr[102] == "responsible_pid"
    assert {u["pid"] for u in unattr} == {103, 200}, f"未归属共享 WebKit 分离失败: {unattr}"

    # 3. Mach Port 单一口径解析校验（缺失必须返回 None，严禁伪造 0）
    sample_top = """
Processes: 412 total, 2 running, 410 sleeping
PID    PORTS
100    245+
101    138-
102    96
"""
    ports_ok = parse_top_ports_output(sample_top, [100, 101, 102])
    assert ports_ok == {100: 245, 101: 138, 102: 96}
    ports_missing = parse_top_ports_output(sample_top, [100, 999])
    assert ports_missing[100] == 245 and ports_missing[999] is None

    # 4. Mach Port 严格单调递增（1267..1276）与显著正斜率必判 FAIL，平稳震荡 PASS
    assert not evaluate_resource_trend([1267 + i for i in range(10)])["pass"]
    assert evaluate_resource_trend([1267 + i for i in range(10)])["strictlyIncreasing"]
    assert not evaluate_resource_trend([1267, 1267, 1269, 1270, 1271, 1272, 1273, 1274, 1275, 1276])["pass"]
    assert evaluate_resource_trend([1200, 1202, 1199, 1201, 1200, 1202, 1199, 1200, 1201, 1200])["pass"]

    # 5. C4 缺测 1 轮或 Mach Port 缺失 1 轮必判 INCOMPLETE/FAIL，严禁填 0
    c4_bad_mem = [{"round": i, "valid": (i != 45), "deltaMiB": (None if i == 45 else 2.0), "machPorts": 200} for i in range(1, 51)]
    res_bad_mem = evaluate_c4_series(c4_bad_mem, 50)
    assert not res_bad_mem["complete"] and res_bad_mem["status"] == "INCOMPLETE" and not res_bad_mem["slopeGatePass"] and not res_bad_mem["machPortsGatePass"]

    c4_bad_port = [{"round": i, "valid": True, "deltaMiB": 2.0, "machPorts": (None if i == 48 else 200)} for i in range(1, 51)]
    res_bad_port = evaluate_c4_series(c4_bad_port, 50)
    assert not res_bad_port["complete"] and not res_bad_port["machPortsGatePass"]

    c4_leak_port = [{"round": i, "valid": True, "deltaMiB": 2.0, "machPorts": (1266 + (i - 40) if i > 40 else 1266)} for i in range(1, 51)]
    res_leak_port = evaluate_c4_series(c4_leak_port, 50)
    assert res_leak_port["complete"] and res_leak_port["slopeGatePass"] and not res_leak_port["machPortsGatePass"]

    c4_good = [{"round": i, "valid": True, "deltaMiB": 2.0, "machPorts": 200} for i in range(1, 51)]
    res_good = evaluate_c4_series(c4_good, 50)
    assert res_good["complete"] and res_good["slopeGatePass"] and res_good["machPortsGatePass"]

    # 6. 窗口 invalid/skipped 与 C0 不完整向下游传播 null（fail-closed）
    win_bad = evaluate_window_samples([10485760.0], invalid_count=1, skipped_count=0, min_valid_samples=1)
    assert not win_bad["complete"] and win_bad["p95"] is None and win_bad["median"] is None
    c0_bad = resolve_c0_baseline([104857600.0], [104857600.0], invalid_count=1, skipped_count=0, min_valid_samples=1)
    assert not c0_bad["complete"] and c0_bad["baseBytes"] is None and c0_bad["baseHostBytes"] is None
    c2_down = evaluate_delta_window([209715200.0, 220200960.0], c0_bad["baseBytes"], 0, 0, 2)
    assert not c2_down["complete"] and c2_down["p95"] is None

    # 7. 退出码严格 fail-closed 验证
    assert resolve_gate_exit_code(True, [], False) == 0
    assert resolve_gate_exit_code(False, ["measurement_completeness"], True) == 3
    assert resolve_gate_exit_code(True, ["c2_single_window_active_delta_p95"], False) == 1
    assert resolve_gate_exit_code(True, ["c2_single_window_active_delta_p95", "c2_3w_total_delta_p95", "c3_canvas_webview_p95"], True) == 0
    assert resolve_gate_exit_code(True, ["c2_single_window_active_delta_p95", "c4_mach_port_non_monotonic"], True) == 1

    print("[SelfTest] ALL_MACOS_SELFTESTS_PASSED (10/10)")


if sys.argv[1] == "selftest":
    run_self_tests()
    sys.exit(0)

(
    _mode,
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
    allow_active_baseline_fail_s,
) = sys.argv[1:14]

profile_dir = Path(profile_dir_str)
control_dir = profile_dir / "control"
output_dir = Path(output_dir_str)
idle_reclaim_secs = int(idle_reclaim_secs_s)
baseline_secs = int(baseline_secs_s)
active_secs = int(active_secs_s)
post_close_wait = int(post_close_wait_s)
cycle_rounds = int(cycle_rounds_s)
allow_active_baseline_fail = allow_active_baseline_fail_s == "1"

METRIC_DEFINITION = (
    "Physical Footprint via `footprint -p <pid> --format json` + Mach Ports via `top -l 1 -stats pid,ports` (strict single-source, no vmmap/RSS fallback, zero-fill forbidden)"
    if metric_tool == "footprint"
    else "Physical Footprint via `vmmap -summary <pid>` + Mach Ports via `top -l 1 -stats pid,ports` (strict single-source, no RSS fallback, zero-fill forbidden)"
)


def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def list_all_processes():
    out = subprocess.check_output(["ps", "-axo", "pid=,ppid=,pgid=,comm=,args="], text=True, stderr=subprocess.DEVNULL)
    procs = []
    for line in out.splitlines():
        parts = line.strip().split(None, 4)
        if len(parts) < 4:
            continue
        try:
            procs.append({
                "pid": int(parts[0]),
                "ppid": int(parts[1]),
                "pgid": int(parts[2]),
                "comm": parts[3],
                "args": parts[4] if len(parts) > 4 else parts[3],
            })
        except ValueError:
            continue
    return procs


_responsible_pid_cache = {}


def query_responsible_pid(pid: int):
    if pid in _responsible_pid_cache:
        return _responsible_pid_cache[pid]
    try:
        res = subprocess.run(
            ["launchctl", "procinfo", str(pid)],
            capture_output=True,
            text=True,
            timeout=2,
        )
        if res.returncode == 0:
            m = re.search(r"responsible\s+pid\s*=\s*(\d+)", res.stdout)
            if m:
                val = int(m.group(1))
                _responsible_pid_cache[pid] = val
                return val
    except Exception:
        pass
    _responsible_pid_cache[pid] = None
    return None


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


def read_mach_ports_batch(pids):
    """单一口径采集整组 PID 的 Mach Ports（`top -l 1 -stats pid,ports`）；失败返回全 None（绝不伪造 0）。"""
    if not pids:
        return {}
    cmd = ["top", "-l", "1", "-stats", "pid,ports"]
    for pid in pids:
        cmd.extend(["-pid", str(pid)])
    try:
        res = subprocess.run(cmd, capture_output=True, text=True, timeout=5)
        if res.returncode != 0:
            return {pid: None for pid in pids}
        return parse_top_ports_output(res.stdout, pids)
    except Exception:
        return {pid: None for pid in pids}


def snapshot_process_group(root_pid: int, root_pgid: int, baseline_webkit_pids: set):
    procs = list_all_processes()
    by_pid = {p["pid"]: p for p in procs}
    if root_pid not in by_pid:
        raise RuntimeError(f"受测 vPaste 进程 (PID={root_pid}) 已意外退出")

    # 仅对新增 WebKit 候选进程查询 responsible pid（按 PID 缓存）
    resp_map = {}
    for p in procs:
        pid = p["pid"]
        if pid in baseline_webkit_pids or pid == root_pid:
            continue
        if any(tok in p["comm"] or tok in p["args"] for tok, _ in WEBKIT_ROLES):
            resp_map[pid] = query_responsible_pid(pid)

    attributed_map, unattributed_shared = classify_webkit_processes(
        procs, root_pid, root_pgid, baseline_webkit_pids, resp_map, str(profile_dir)
    )
    selected_pids = sorted(attributed_map.keys())
    ports_map = read_mach_ports_batch(selected_pids)

    by_role = {}
    rows = []
    host_bytes = 0
    webkit_bytes = 0
    webkit_count = 0
    total_mach_ports = 0
    mach_ports_valid = True

    for pid in selected_pids:
        if pid not in by_pid:
            return None
        p = by_pid[pid]
        comm = p["comm"]
        role = "host" if pid == root_pid else "other"
        for token, rname in WEBKIT_ROLES:
            if token in comm or token in p["args"]:
                role = rname
                break
        fp = strict_physical_footprint_bytes(pid)
        if fp is None:
            # 任一归属进程无法通过锁定工具读出物理足迹时整帧丢弃（严禁回退 RSS）
            return None
        mp = ports_map.get(pid)
        if mp is None:
            mach_ports_valid = False
        else:
            total_mach_ports += mp

        by_role[role] = by_role.get(role, 0) + fp
        if pid == root_pid:
            host_bytes += fp
        elif role.startswith("webkit:"):
            webkit_bytes += fp
            webkit_count += 1
        rows.append({
            "pid": pid,
            "comm": comm,
            "role": role,
            "attributionSource": attributed_map[pid],
            "physicalFootprintBytes": fp,
            "machPorts": mp,
        })

    # 对无法归属本应用的全局共享 WebKit XPC 仅做独立观测标注，绝不计入 totalFootprintBytes
    for u in unattributed_shared:
        u["physicalFootprintBytes"] = strict_physical_footprint_bytes(u["pid"])

    now_dt = datetime.now(timezone.utc)
    total_bytes = sum(r["physicalFootprintBytes"] for r in rows)
    return {
        "valid": mach_ports_valid,
        "timestampUtc": now_dt.isoformat(),
        "timestampUnixMs": int(now_dt.timestamp() * 1000),
        "totalFootprintBytes": total_bytes,
        "hostFootprintBytes": host_bytes,
        "webkitFootprintBytes": webkit_bytes,
        "webkitProcessCount": webkit_count,
        "processCount": len(rows),
        "machPorts": total_mach_ports if mach_ports_valid else None,
        "byRoleBytes": by_role,
        "processes": rows,
        "unattributedSharedWebKit": unattributed_shared,
    }


def format_frame(snap, baseline_bytes):
    delta_bytes = (snap["totalFootprintBytes"] - baseline_bytes) if baseline_bytes is not None else None
    return {
        "timestampUtc": snap["timestampUtc"],
        "timestampUnixMs": snap["timestampUnixMs"],
        "totalFootprintBytes": snap["totalFootprintBytes"],
        "hostFootprintBytes": snap["hostFootprintBytes"],
        "webkitFootprintBytes": snap["webkitFootprintBytes"],
        "deltaBytes": int(delta_bytes) if delta_bytes is not None else None,
        "webkitProcessCount": snap["webkitProcessCount"],
        "machPorts": snap["machPorts"],
        "unattributedSharedWebKitCount": len(snap.get("unattributedSharedWebKit", [])),
    }


def sample_window(root_pid: int, root_pgid: int, baseline_webkit_pids: set, duration_s: int):
    samples = []
    invalid_count = 0
    skipped_churn = 0
    min_valid_samples = max(1, int(duration_s * 0.5))
    t0 = time.monotonic()
    while time.monotonic() - t0 < duration_s:
        snap = snapshot_process_group(root_pid, root_pgid, baseline_webkit_pids)
        if snap is None:
            skipped_churn += 1
        elif not snap["valid"]:
            invalid_count += 1
        else:
            samples.append(snap)
        rem = duration_s - (time.monotonic() - t0)
        if rem > 0:
            time.sleep(min(1.0, rem))
    return {
        "samples": samples,
        "validCount": len(samples),
        "invalidCount": invalid_count,
        "skippedChurn": skipped_churn,
        "minValidSamples": min_valid_samples,
        "complete": (invalid_count == 0 and skipped_churn == 0 and len(samples) >= min_valid_samples),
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


def collect_residual_curve(root_pid: int, root_pgid: int, baseline_webkit_pids: set, checkpoints, start_mono: float, base_bytes, prefix: str, missing_points: list):
    curve = {}
    for cp in checkpoints:
        wait = cp - (time.monotonic() - start_mono)
        if wait > 0:
            time.sleep(wait)
        snap = None
        for _ in range(5):
            snap = snapshot_process_group(root_pid, root_pgid, baseline_webkit_pids)
            if snap is not None and snap["valid"]:
                break
            time.sleep(0.15)
        snap_valid = (snap is not None and snap["valid"] and base_bytes is not None)
        if not snap_valid:
            missing_points.append(f"{prefix}_t{cp}s")
        delta_bytes = (snap["totalFootprintBytes"] - base_bytes) if snap_valid else None
        now_dt = datetime.now(timezone.utc)
        curve[f"t{cp}s"] = {
            "seconds": cp,
            "valid": snap_valid,
            "timestampUtc": snap["timestampUtc"] if snap_valid else now_dt.isoformat(),
            "timestampUnixMs": snap["timestampUnixMs"] if snap_valid else int(now_dt.timestamp() * 1000),
            "deltaBytes": int(delta_bytes) if delta_bytes is not None else None,
            "deltaMiB": to_mib(delta_bytes),
            "totalFootprintBytes": snap["totalFootprintBytes"] if snap_valid else None,
            "hostFootprintBytes": snap["hostFootprintBytes"] if snap_valid else None,
            "webkitFootprintBytes": snap["webkitFootprintBytes"] if snap_valid else None,
            "webkitProcessCount": snap["webkitProcessCount"] if snap_valid else None,
            "machPorts": snap["machPorts"] if snap_valid else None,
            "byRoleBytes": snap["byRoleBytes"] if snap_valid else None,
            "unattributedSharedWebKit": snap["unattributedSharedWebKit"] if snap_valid else None,
        }
    return curve


baseline_webkit_pids = {
    p["pid"]
    for p in list_all_processes()
    if any(tok in p["comm"] or tok in p["args"] for tok, _ in WEBKIT_ROLES)
}

env = os.environ.copy()
env["VPASTE_PLUGIN_GATE_HARNESS"] = "1"
env["VPASTE_PLUGIN_GATE_PROFILE_DIR"] = str(profile_dir)
env["VPASTE_PLUGIN_GATE_RECLAIM_MODE"] = reclaim_mode
env["VPASTE_PLUGIN_GATE_IDLE_RECLAIM_SECS"] = str(idle_reclaim_secs)

proc = subprocess.Popen([binary_path], env=env, start_new_session=True)
ready_file = control_dir / "ready.json"
missing_points = []
unattributed_observed = []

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
    root_pgid = os.getpgid(root_pid)
    print(f"[Ready] PID={root_pid} PGID={root_pgid} MetricTool={metric_tool} ReclaimMode={reclaim_mode}")

    # C0: 纯原生空闲基线
    print(f"[C0] 采样纯原生空闲基线 ({baseline_secs}s @ 1Hz)...")
    send_command({"action": "ping"})
    c0_win = sample_window(root_pid, root_pgid, baseline_webkit_pids, baseline_secs)
    if not c0_win["samples"]:
        raise RuntimeError(
            f"C0 期间未能通过 {metric_tool} + top 采集到任何有效样本 (invalid={c0_win['invalidCount']}, skipped={c0_win['skippedChurn']})，请检查权限。"
        )
    c0_base = resolve_c0_baseline(
        [float(s["totalFootprintBytes"]) for s in c0_win["samples"]],
        [float(s["hostFootprintBytes"]) for s in c0_win["samples"]],
        c0_win["invalidCount"],
        c0_win["skippedChurn"],
        c0_win["minValidSamples"],
    )
    if not c0_base["complete"]:
        missing_points.append(
            f"c0_baseline_window(valid={c0_win['validCount']},invalid={c0_win['invalidCount']},skipped={c0_win['skippedChurn']})"
        )
    base_bytes = c0_base["baseBytes"]
    base_host_bytes = c0_base["baseHostBytes"]
    c0_max_wk = max(s["webkitProcessCount"] for s in c0_win["samples"]) if c0_base["complete"] else None
    print(f"[C0] Base Footprint Median = {to_mib(base_bytes)} MiB (MaxWebKitXPC={c0_max_wk}, valid={c0_win['validCount']}, invalid={c0_win['invalidCount']}, skipped={c0_win['skippedChurn']})")

    # C1: 无窗逻辑执行
    print("[C1] 执行无窗文本逻辑基准 (20 轮 x 64 KiB)...")
    c1_ack = send_command({"action": "run_c1_headless", "rounds": 20, "payloadBytes": 65536})
    c1_snap = snapshot_process_group(root_pid, root_pgid, baseline_webkit_pids)
    if c1_snap is None or not c1_snap["valid"]:
        missing_points.append("c1_snapshot")
        c1_max_wk = None
    else:
        c1_max_wk = c1_snap["webkitProcessCount"]

    # C2: 单窗声明式 16 组件
    print(f"[C2] 打开单窗声明式 16 组件并采样活跃足迹 ({active_secs}s)...")
    c2_cold = send_command({"action": "open_declarative", "slot": 0, "cardCount": 50, "textBytes": 20480})
    send_command({"action": "interact_declarative", "slot": 0, "steps": 12})
    c2_win = sample_window(root_pid, root_pgid, baseline_webkit_pids, active_secs)
    c2_eval = evaluate_delta_window(
        [float(s["totalFootprintBytes"]) for s in c2_win["samples"]],
        base_bytes,
        c2_win["invalidCount"],
        c2_win["skippedChurn"],
        c2_win["minValidSamples"],
    )
    if not c2_eval["complete"]:
        missing_points.append(
            f"c2_active_window(valid={c2_win['validCount']},invalid={c2_win['invalidCount']},skipped={c2_win['skippedChurn']})"
        )
        c2_delta_p95 = None
        c2_delta_median = None
    else:
        c2_delta_p95 = c2_eval["p95"]
        c2_delta_median = c2_eval["median"]
        if c2_win["samples"]:
            unattributed_observed.extend(c2_win["samples"][-1].get("unattributedSharedWebKit", []))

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
    snap_2w = snapshot_process_group(root_pid, root_pgid, baseline_webkit_pids)
    if snap_2w is None or not snap_2w["valid"] or base_bytes is None:
        missing_points.append("c2_2w_snapshot")
        delta_2w = None
    else:
        delta_2w = snap_2w["totalFootprintBytes"] - base_bytes

    send_command({"action": "open_declarative", "slot": 2, "cardCount": 50, "textBytes": 20480})
    send_command({"action": "interact_declarative", "slot": 2, "steps": 6})
    c2_3w_win = sample_window(root_pid, root_pgid, baseline_webkit_pids, 12)
    c2_3w_eval = evaluate_delta_window(
        [float(s["totalFootprintBytes"]) for s in c2_3w_win["samples"]],
        base_bytes,
        c2_3w_win["invalidCount"],
        c2_3w_win["skippedChurn"],
        c2_3w_win["minValidSamples"],
    )
    if not c2_3w_eval["complete"]:
        missing_points.append(
            f"c2_3w_window(valid={c2_3w_win['validCount']},invalid={c2_3w_win['invalidCount']},skipped={c2_3w_win['skippedChurn']})"
        )
        c2_3w_p95 = None
    else:
        c2_3w_p95 = c2_3w_eval["p95"]
    marginal_avg = ((c2_3w_p95 - c2_delta_p95) / 2.0) if (c2_3w_p95 is not None and c2_delta_p95 is not None) else None

    # C2 关窗 0/5/15/30/60s 残差曲线
    checkpoints = sorted({cp for cp in (0, 5, 15, 30, post_close_wait) if cp <= post_close_wait})
    c2_close = send_command({"action": "close_window", "all": True})
    c2_residual = collect_residual_curve(
        root_pid, root_pgid, baseline_webkit_pids, checkpoints, time.monotonic(), base_bytes, "c2_residual", missing_points
    )

    # C3: 32 MiB/40MP 离线画布 + 10.49MP/40MP 双导出
    print("[C3] 打开 32 MiB/40MP 离线画布并采样活跃足迹与双档导出回落...")
    c3_open = send_command({"action": "open_canvas_c3", "width": 8000, "height": 5000, "previewMaxEdge": 2048}, timeout_s=35)
    c3_win = sample_window(root_pid, root_pgid, baseline_webkit_pids, 12)
    c3_wk_eval = evaluate_window_samples(
        [float(s["webkitFootprintBytes"]) for s in c3_win["samples"]],
        c3_win["invalidCount"],
        c3_win["skippedChurn"],
        c3_win["minValidSamples"],
    )
    c3_total_eval = evaluate_delta_window(
        [float(s["totalFootprintBytes"]) for s in c3_win["samples"]],
        base_bytes,
        c3_win["invalidCount"],
        c3_win["skippedChurn"],
        c3_win["minValidSamples"],
    )
    if not c3_wk_eval["complete"] or not c3_total_eval["complete"]:
        missing_points.append(
            f"c3_active_window(valid={c3_win['validCount']},invalid={c3_win['invalidCount']},skipped={c3_win['skippedChurn']})"
        )
        c3_wk_p95 = None
        c3_total_p95 = None
    else:
        c3_wk_p95 = c3_wk_eval["p95"]
        c3_total_p95 = c3_total_eval["p95"]

    c3_export_10mp = send_command({"action": "export_canvas_c3", "width": 8000, "height": 5000, "exportWidth": 4096, "exportHeight": 2560}, timeout_s=45)
    time.sleep(5)
    c3_post_10 = snapshot_process_group(root_pid, root_pgid, baseline_webkit_pids)
    if c3_post_10 is None or not c3_post_10["valid"] or base_host_bytes is None:
        missing_points.append("c3_post_export_10mp")
        c3_host_delta_5s_10mp = None
    else:
        c3_host_delta_5s_10mp = c3_post_10["hostFootprintBytes"] - base_host_bytes

    c3_export_40mp = send_command({"action": "export_canvas_c3", "width": 8000, "height": 5000}, timeout_s=90)
    time.sleep(5)
    c3_post_40 = snapshot_process_group(root_pid, root_pgid, baseline_webkit_pids)
    if c3_post_40 is None or not c3_post_40["valid"] or base_host_bytes is None:
        missing_points.append("c3_post_export_40mp")
        c3_host_delta_5s_40mp = None
    else:
        c3_host_delta_5s_40mp = c3_post_40["hostFootprintBytes"] - base_host_bytes

    c3_close = send_command({"action": "close_window"})
    c3_residual = collect_residual_curve(
        root_pid, root_pgid, baseline_webkit_pids, checkpoints, time.monotonic(), base_bytes, "c3_residual", missing_points
    )

    # C4: 50 轮开闭压测 + 第 50 轮关闭后自然回收 60s 残差曲线
    print(f"[C4] 执行连续 {cycle_rounds} 轮开闭压测（含 Mach Ports 监控与第 {cycle_rounds} 轮后自然回收残差）...")
    c4_rounds = []
    warm_ready = []
    c4_final_close_mono = None
    for r in range(1, cycle_rounds + 1):
        oa = send_command({"action": "open_declarative", "slot": 0, "cardCount": 50, "textBytes": 20480})
        send_command({"action": "interact_declarative", "slot": 0, "steps": 4})
        send_command({"action": "close_window", "slot": 0})
        if r == cycle_rounds:
            c4_final_close_mono = time.monotonic()
        time.sleep(0.6)
        snap = None
        for _ in range(5):
            snap = snapshot_process_group(root_pid, root_pgid, baseline_webkit_pids)
            if snap is not None and snap["valid"]:
                break
            time.sleep(0.15)
        rms = float(oa["data"]["createToReadyMs"])
        if r >= 2:
            warm_ready.append(rms)
        if snap is None or not snap["valid"] or base_bytes is None:
            missing_points.append(f"c4_round_{r}")
            now_dt = datetime.now(timezone.utc)
            c4_rounds.append({
                "round": r,
                "valid": False,
                "timestampUtc": now_dt.isoformat(),
                "timestampUnixMs": int(now_dt.timestamp() * 1000),
                "reused": bool(oa["data"]["reused"]),
                "createToReadyMs": rms,
                "totalFootprintBytes": None,
                "hostFootprintBytes": None,
                "webkitFootprintBytes": None,
                "deltaBytes": None,
                "deltaMiB": None,
                "webkitProcessCount": None,
                "machPorts": None,
            })
        else:
            delta_b = snap["totalFootprintBytes"] - base_bytes
            c4_rounds.append({
                "round": r,
                "valid": True,
                "timestampUtc": snap["timestampUtc"],
                "timestampUnixMs": snap["timestampUnixMs"],
                "reused": bool(oa["data"]["reused"]),
                "createToReadyMs": rms,
                "totalFootprintBytes": snap["totalFootprintBytes"],
                "hostFootprintBytes": snap["hostFootprintBytes"],
                "webkitFootprintBytes": snap["webkitFootprintBytes"],
                "deltaBytes": int(delta_b),
                "deltaMiB": to_mib(delta_b),
                "webkitProcessCount": snap["webkitProcessCount"],
                "machPorts": snap["machPorts"],
            })

    # 第 50 轮关闭后严禁立即 shutdown，等待完整自然回收周期采集 0/5/15/30/60s 残差曲线
    print(f"[C4-PostClose] 等待第 {cycle_rounds} 轮后自然回收并采样 0/5/15/30/{post_close_wait}s 残差曲线...")
    c4_post_residual = collect_residual_curve(
        root_pid,
        root_pgid,
        baseline_webkit_pids,
        checkpoints,
        c4_final_close_mono if c4_final_close_mono is not None else time.monotonic(),
        base_bytes,
        "c4_post_residual",
        missing_points,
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
c4_res_60 = c4_post_residual[f"t{post_close_wait}s"]["deltaMiB"]
all_c2_res_valid = all(c2_residual[f"t{cp}s"]["valid"] for cp in checkpoints)
all_c3_res_valid = all(c3_residual[f"t{cp}s"]["valid"] for cp in checkpoints)
all_c4_res_valid = all(c4_post_residual[f"t{cp}s"]["valid"] for cp in checkpoints)
total_win_invalid = c0_win["invalidCount"] + c2_win["invalidCount"] + c2_3w_win["invalidCount"] + c3_win["invalidCount"]
total_win_skipped = c0_win["skippedChurn"] + c2_win["skippedChurn"] + c2_3w_win["skippedChurn"] + c3_win["skippedChurn"]
measurement_complete = (
    len(missing_points) == 0
    and total_win_invalid == 0
    and total_win_skipped == 0
    and c4_eval["complete"]
    and all_c2_res_valid
    and all_c3_res_valid
    and all_c4_res_valid
)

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
    "c0_zero_webview": {
        "threshold": "0 attributed WebKit XPC",
        "observed": str(c0_max_wk) if c0_max_wk is not None else "INCOMPLETE",
        "pass": c0_max_wk is not None and c0_max_wk == 0,
    },
    "c1_headless_zero_webview": {
        "threshold": "0 attributed WebKit XPC",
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
        "observed": c4_eval["slopeObserved"],
        "pass": c4_eval["slopeGatePass"],
    },
    "c4_post_50round_60s_residual": {
        "threshold": "<= 10 MiB (natural post-50 reclaim, all checkpoints valid)",
        "observed": f"{c4_res_60} MiB" if (all_c4_res_valid and c4_res_60 is not None) else "INCOMPLETE",
        "pass": all_c4_res_valid and c4_res_60 is not None and c4_res_60 <= 10.0,
    },
    "c4_mach_port_non_monotonic": {
        "threshold": "non-strictly-increasing AND (tail slope <= 0 OR 95% CI low <= 0) for Mach Ports",
        "observed": c4_eval["machPortsObserved"],
        "pass": c4_eval["machPortsGatePass"],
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
    advice = f"当前策略 ({reclaim_mode}) 全部 16 项预注册红线 PASS，可直接作为 macOS M2 正式基线。"
elif not gates["security_zero_outbound_and_isolation"]["pass"] or not gates["c0_zero_webview"]["pass"] or not gates["c1_headless_zero_webview"]["pass"]:
    advice = "触发一票否决安全或日常零感红线，须先修复隔离边界后再复测。"
elif (
    not gates["c2_post_close_60s_residual"]["pass"]
    or not gates["c3_post_close_60s_residual"]["pass"]
    or not gates["c4_post_50round_60s_residual"]["pass"]
    or not gates["c4_50round_slope_and_ci95"]["pass"]
):
    advice = "60s 残差或 50 轮斜率超标：先对比 Level 2 (--reclaim-mode idle-30s)；若仍 >10 MiB 则升级 Level 4（独立 XPC Service / Helper Process 回收）。"
else:
    advice = f"存在未通过门禁项 ({', '.join(failed)})，请按详细指标评估 D8 Level 2–4 缓解方案。"

exit_code = resolve_gate_exit_code(measurement_complete, failed, allow_active_baseline_fail)

report = {
    "schemaVersion": "m0-pr4-webview-gate-v3",
    "generatedAtUtc": datetime.now(timezone.utc).isoformat(),
    "platform": "macos",
    "os": platform.platform(),
    "arch": platform.machine(),
    "metricTool": metric_tool,
    "machPortTool": "top -l 1 -stats pid,ports",
    "metricDefinition": METRIC_DEFINITION,
    "attributionPolicy": "Attributed strictly via vPaste PID descendant tree, PGID, launchctl responsible pid, or isolated profile_dir arg; unattributed global/shared WebKit XPC processes are listed separately and excluded from vPaste footprint totals.",
    "gitSha": git_sha,
    "binaryPath": binary_path,
    "binarySha256": sha256_file(binary_path),
    "reclaimMode": reclaim_mode,
    "idleReclaimSeconds": idle_reclaim_secs,
    "measurementComplete": measurement_complete,
    "missingPoints": missing_points,
    "overallPass": overall_pass,
    "failedGates": failed,
    "exitCode": exit_code,
    "allowActiveBaselineFail": allow_active_baseline_fail,
    "mitigationRecommendation": advice,
    "unattributedSharedWebKitObserved": unattributed_observed,
    "gates": gates,
    "metrics": {
        "c0": {
            "baseFootprintBytes": int(base_bytes) if base_bytes is not None else None,
            "baseHostBytes": int(base_host_bytes) if base_host_bytes is not None else None,
            "baseFootprintMiB": to_mib(base_bytes),
            "baseHostMiB": to_mib(base_host_bytes),
            "maxWebKitXpc": c0_max_wk,
            "validCount": c0_win["validCount"],
            "invalidCount": c0_win["invalidCount"],
            "skippedChurn": c0_win["skippedChurn"],
            "complete": c0_base["complete"],
            "frames": [format_frame(s, base_bytes) for s in c0_win["samples"]],
        },
        "c1": {"workload": c1_ack["data"], "webkitProcessCount": c1_max_wk},
        "c2": {
            "coldReadyMs": c2_cold["data"]["createToReadyMs"],
            "warmReadyP50Ms": warm_p50,
            "warmReadyP95Ms": warm_p95,
            "validCount": c2_win["validCount"],
            "invalidCount": c2_win["invalidCount"],
            "skippedChurn": c2_win["skippedChurn"],
            "complete": c2_eval["complete"],
            "activeDeltaMedianBytes": int(c2_delta_median) if c2_delta_median is not None else None,
            "activeDeltaP95Bytes": int(c2_delta_p95) if c2_delta_p95 is not None else None,
            "activeDeltaMedianMiB": to_mib(c2_delta_median),
            "activeDeltaP95MiB": to_mib(c2_delta_p95),
            "frames": [format_frame(s, base_bytes) for s in c2_win["samples"]],
            "closeAck": c2_close["data"],
            "residualCurve": c2_residual,
        },
        "c2_3w": {
            "validCount": c2_3w_win["validCount"],
            "invalidCount": c2_3w_win["invalidCount"],
            "skippedChurn": c2_3w_win["skippedChurn"],
            "complete": c2_3w_eval["complete"],
            "twoWindowDeltaMiB": to_mib(delta_2w),
            "threeWindowDeltaP95Bytes": int(c2_3w_p95) if c2_3w_p95 is not None else None,
            "threeWindowDeltaP95MiB": to_mib(c2_3w_p95),
            "marginalAvgMiB": to_mib(marginal_avg),
            "frames": [format_frame(s, base_bytes) for s in c2_3w_win["samples"]],
        },
        "c3": {
            "open": c3_open["data"],
            "validCount": c3_win["validCount"],
            "invalidCount": c3_win["invalidCount"],
            "skippedChurn": c3_win["skippedChurn"],
            "complete": (c3_wk_eval["complete"] and c3_total_eval["complete"]),
            "webkitP95Bytes": int(c3_wk_p95) if c3_wk_p95 is not None else None,
            "totalDeltaP95Bytes": int(c3_total_p95) if c3_total_p95 is not None else None,
            "webkitP95MiB": to_mib(c3_wk_p95),
            "totalDeltaP95MiB": to_mib(c3_total_p95),
            "frames": [format_frame(s, base_bytes) for s in c3_win["samples"]],
            "export10Mp": c3_export_10mp["data"],
            "hostDeltaAfterExport5s10MpMiB": to_mib(c3_host_delta_5s_10mp),
            "export40Mp": c3_export_40mp["data"],
            "hostDeltaAfterExport5s40MpMiB": to_mib(c3_host_delta_5s_40mp),
            "closeAck": c3_close["data"],
            "residualCurve": c3_residual,
        },
        "c4": {
            "totalRounds": cycle_rounds,
            "validRounds": c4_eval["validRounds"],
            "missingRounds": c4_eval["missingRounds"],
            "complete": c4_eval["complete"],
            "tailRegression": c4_eval["tailRegression"],
            "machPortsTrend": c4_eval["machPortsTrend"],
            "rounds": c4_rounds,
            "postResidualCurve": c4_post_residual,
        },
        "security": {"canaryConnections": canary_state["connections"], "canaryBytes": canary_state["bytes"], "adversarial": sec_ack["data"]},
        "a11yIme": a11y_ack["data"],
        "finalHostState": final_state["data"],
    },
}

(output_dir / "report.json").write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")

md = [
    "# vPaste 3.0.0 M0-PR4 macOS Release 受限 WKWebView 门禁实测报告 (R6)",
    "",
    f"- **生成时间 (UTC)**：{report['generatedAtUtc']}",
    f"- **系统 / 架构**：{report['os']} ({report['arch']})",
    f"- **单一权威口径**：`{metric_tool}` + `top -l 1 -stats pid,ports` — {METRIC_DEFINITION}",
    f"- **进程归属策略**：按 vPaste PID 树 / PGID / `launchctl responsible pid` / `profile_dir` 精确归属；未唯一归属的全局共享 WebKit XPC 单独列报不混算（本次观测 {len(unattributed_observed)} 条）",
    f"- **Git SHA**：`{git_sha}`",
    f"- **回收策略**：`{reclaim_mode}`（idle={idle_reclaim_secs}s）",
    f"- **采样完整性**：**{'COMPLETE' if measurement_complete else 'INCOMPLETE'}**",
    f"- **总判定**：**{'PASS' if overall_pass else 'FAIL'}**（ExitCode={exit_code}）",
    f"- **D8 缓解建议**：{advice}",
    "",
    "| 门禁项 | 预注册红线 | 实测观测值 | 判定 |",
    "| :--- | :--- | :--- | :---: |",
]
for k, g in gates.items():
    md.append(f"| `{k}` | {g['threshold']} | {g['observed']} | **{'PASS' if g['pass'] else 'FAIL'}** |")
if unattributed_observed:
    md.extend([
        "",
        "## 未唯一归属本应用的外部/全局共享 WebKit XPC（未计入 vPaste 私有内存）",
        "",
        "| PID | PPID | Responsible PID | Role | Physical Footprint (Bytes) | 说明 |",
        "| ---: | ---: | ---: | :--- | ---: | :--- |",
    ])
    for u in unattributed_observed:
        md.append(f"| {u['pid']} | {u['ppid']} | {u.get('responsiblePid')} | `{u['role']}` | {u.get('physicalFootprintBytes')} | {u['note']} |")
(output_dir / "report.md").write_text("\n".join(md) + "\n", encoding="utf-8")

print("=================================================================")
print(f"macOS 实测完成！完整性: {'COMPLETE' if measurement_complete else 'INCOMPLETE'} | 总判定: {'PASS' if overall_pass else 'FAIL (' + ', '.join(failed) + ')'} | ExitCode: {exit_code}")
print(f"JSON 报告 : {output_dir / 'report.json'}")
print(f"MD 报告   : {output_dir / 'report.md'}")
print(f"缓解建议  : {advice}")
print("=================================================================")
sys.exit(exit_code)
PYEOF
}

if [[ "$SELF_TEST" -eq 1 ]]; then
  echo "[SelfTest] 开始执行 macOS 门禁脚本 P1 自动化回归校验..."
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

  # 4-10. 直接执行主引擎内同一份 Python 统计、归属、Mach Port 与退出码自测
  run_python_engine selftest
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

# P1-1：开跑前显式核验单一权威采样工具与 Mach Port 采样工具存在性及权限，严禁静默降级混用口径
if ! command -v "$METRIC_TOOL" >/dev/null 2>&1; then
  echo "Error: 所需权威内存工具 '$METRIC_TOOL' 不存在。请安装 Xcode Command Line Tools，脚本严禁静默降级到 RSS。" >&2
  exit 2
fi

if ! command -v top >/dev/null 2>&1; then
  echo "Error: 所需 Mach Port 单一口径工具 'top' 不存在。" >&2
  exit 2
fi

if ! top -l 1 -stats pid,ports -pid "$$" >/dev/null 2>&1; then
  echo "Error: 'top -l 1 -stats pid,ports -pid \$\$' 执行失败，无法采集权威 Mach Ports，严禁伪造 0。" >&2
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
echo "vPaste 3.0.0 M0-PR4 macOS 受限 WKWebView 门禁实测 (R6)"
echo "Binary      : $BINARY_PATH"
echo "Git SHA     : $GIT_SHA"
echo "ProfileDir  : $PROFILE_DIR"
echo "OutputDir   : $OUTPUT_DIR"
echo "ReclaimMode : $RECLAIM_MODE (idle=${IDLE_RECLAIM_SECS}s)"
echo "MetricTool  : $METRIC_TOOL + top(ports) (单一权威 Physical Footprint + Mach Ports，严禁 RSS/0 填充)"
echo "注意：建议使用 sudo 运行以保证 footprint 与 launchctl procinfo responsible pid 精确归属。"
echo "================================================================="

run_python_engine run "$BINARY_PATH" "$PROFILE_DIR" "$OUTPUT_DIR" "$RECLAIM_MODE" "$METRIC_TOOL" \
  "$IDLE_RECLAIM_SECS" "$BASELINE_SECONDS" "$ACTIVE_SECONDS" "$POST_CLOSE_WAIT" "$CYCLE_ROUNDS" \
  "$GIT_SHA" "$ALLOW_ACTIVE_BASELINE_FAIL"
