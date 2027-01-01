#!/usr/bin/env bash
set -euo pipefail

# vPaste 3.0.0 Milestone 0 (PR4) — macOS 真机节点 #1 受限插件 WKWebView 内存与安全门禁一键实测脚本
#
# 口径与 Windows 版 measure-plugin-webview-memory.ps1 100% 对齐 Master RFC v1 D8：
# - 使用隔离临时目录 (.vpaste-plugin-gate-profile)，绝不触碰真实用户剪贴板或历史数据库；
# - 精确归集主进程 vPaste 与关联 XPC (com.apple.WebKit.WebContent / Networking / GPU) 的 Physical Footprint
#   （优先调用 `footprint --format json`，缺失或受限时回退 `vmmap -summary` / `ps` 并明确标注）；
# - 依次实测 C0 (30s 1Hz 空闲中位数) / C1 (无窗逻辑 0 WebView) / C2 (单窗 16 组件) /
#   C2-3W (3 窗并发总增量与边际增量) / C3 (32 MiB/40MP 离线画布与导出回落) /
#   关窗 0/5/15/30/60s 残差曲线 / C4 (50 轮开闭末 10 轮线性拟合 + 95% CI) /
#   零外联对抗测试 (本机 TCP 哨兵 0 字节断言) / 无障碍与中文 IME 校验；
# - 自动输出 JSON + Markdown 报告及 D8 Level 1–4 客观缓解建议。

BINARY_PATH=""
PROFILE_DIR=""
OUTPUT_DIR=""
RECLAIM_MODE="destroy"
IDLE_RECLAIM_SECS=30
BASELINE_SECONDS=30
ACTIVE_SECONDS=20
POST_CLOSE_WAIT=60
CYCLE_ROUNDS=50

usage() {
  cat <<'EOF'
Usage:
  bash scripts/measure-plugin-webview-memory-macos.sh --binary <path-to-vPaste-release-bin> [options]

Options:
  --binary <path>           已编译的 macOS Release vPaste 二进制路径（例如 src-tauri/target/release/vPaste 或 .app/Contents/MacOS/vPaste）
  --profile-dir <dir>       隔离临时配置目录（目录名必须以 vpaste-plugin-gate- 开头）
  --output-dir <dir>        报告输出目录（生成 report.json, report.md, telemetry.jsonl）
  --reclaim-mode <mode>     destroy | idle-30s（默认 destroy）
  --idle-reclaim-secs <n>   idle-30s 模式下的闲置硬回收秒数（默认 30）
  --baseline-seconds <n>    C0 基线采样时长（默认 30）
  --active-seconds <n>      C2 活跃采样时长（默认 20）
  --post-close-wait <n>     关窗残差最末观测秒数（默认 60）
  --cycle-rounds <n>        C4 连续开闭压测轮数（默认 50）
  -h, --help                显示帮助
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY_PATH="$2"; shift 2 ;;
    --profile-dir) PROFILE_DIR="$2"; shift 2 ;;
    --output-dir) OUTPUT_DIR="$2"; shift 2 ;;
    --reclaim-mode) RECLAIM_MODE="$2"; shift 2 ;;
    --idle-reclaim-secs) IDLE_RECLAIM_SECS="$2"; shift 2 ;;
    --baseline-seconds) BASELINE_SECONDS="$2"; shift 2 ;;
    --active-seconds) ACTIVE_SECONDS="$2"; shift 2 ;;
    --post-close-wait) POST_CLOSE_WAIT="$2"; shift 2 ;;
    --cycle-rounds) CYCLE_ROUNDS="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; usage; exit 2 ;;
  esac
done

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

if ! command -v python3 >/dev/null 2>&1; then
  echo "Error: python3 is required for footprint/OLS/TCP canary measurement." >&2
  exit 2
fi

RUN_STAMP="$(date -u +%Y%m%d-%H%M%S)"
if [[ -z "$PROFILE_DIR" ]]; then
  PROFILE_DIR="/tmp/vpaste-plugin-gate-${RECLAIM_MODE}-${RUN_STAMP}"
fi
if [[ -z "$OUTPUT_DIR" ]]; then
  OUTPUT_DIR="/tmp/vpaste-m0-pr4-report-macos-${RECLAIM_MODE}-${RUN_STAMP}"
fi

PROFILE_LEAF="$(basename "$PROFILE_DIR")"
if [[ "$PROFILE_LEAF" != vpaste-plugin-gate-* ]]; then
  echo "Error: profile directory basename must start with 'vpaste-plugin-gate-': $PROFILE_DIR" >&2
  exit 2
fi

mkdir -p "$PROFILE_DIR/control" "$OUTPUT_DIR"
printf 'vpaste-plugin-gate-v1\n' > "$PROFILE_DIR/.vpaste-plugin-gate-profile"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
GIT_SHA="$(git -C "$REPO_ROOT" rev-parse HEAD 2>/dev/null || echo 'unknown')"

echo "================================================================="
echo "vPaste 3.0.0 M0-PR4 macOS 受限 WKWebView 门禁实测"
echo "Binary      : $BINARY_PATH"
echo "Git SHA     : $GIT_SHA"
echo "ProfileDir  : $PROFILE_DIR"
echo "OutputDir   : $OUTPUT_DIR"
echo "ReclaimMode : $RECLAIM_MODE (idle=${IDLE_RECLAIM_SECS}s)"
echo "注意：开始前请关闭 Safari / Mail 等无关 WebKit 宿主，减少 XPC 共享干扰。"
echo "================================================================="

# 使用系统 python3 执行精确的进程启动、footprint/vmmap/ps 物理足迹归集、TCP 零字节哨兵与 OLS 95% CI 回归
python3 - "$BINARY_PATH" "$PROFILE_DIR" "$OUTPUT_DIR" "$RECLAIM_MODE" "$IDLE_RECLAIM_SECS" \
  "$BASELINE_SECONDS" "$ACTIVE_SECONDS" "$POST_CLOSE_WAIT" "$CYCLE_ROUNDS" "$GIT_SHA" <<'PYEOF'
import hashlib
import json
import math
import os
import platform
import re
import shutil
import signal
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
    idle_reclaim_secs_s,
    baseline_secs_s,
    active_secs_s,
    post_close_wait_s,
    cycle_rounds_s,
    git_sha,
) = sys.argv[1:11]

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

HAS_FOOTPRINT = shutil.which("footprint") is not None
HAS_VMMAP = shutil.which("vmmap") is not None
FOOTPRINT_METHOD = "footprint" if HAS_FOOTPRINT else ("vmmap" if HAS_VMMAP else "ps-rss-fallback")


def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def list_all_processes():
    out = subprocess.check_output(["ps", "-axo", "pid=,ppid=,rss=,comm="], text=True, stderr=subprocess.DEVNULL)
    procs = []
    for line in out.splitlines():
        parts = line.strip().split(None, 3)
        if len(parts) < 4:
            continue
        try:
            pid = int(parts[0])
            ppid = int(parts[1])
            rss_kib = int(parts[2])
            comm = parts[3]
            procs.append((pid, ppid, rss_kib * 1024, comm))
        except ValueError:
            continue
    return procs


def physical_footprint_bytes(pid: int, fallback_rss_bytes: int) -> int:
    if HAS_FOOTPRINT:
        try:
            res = subprocess.run(
                ["footprint", "-p", str(pid), "--format", "json"],
                capture_output=True,
                text=True,
                timeout=3,
            )
            if res.returncode == 0 and res.stdout.strip():
                data = json.loads(res.stdout)
                # footprint json 兼容多种 macOS 版本字段路径
                if isinstance(data, dict):
                    for key in ("phys_footprint", "footprint"):
                        if key in data and isinstance(data[key], (int, float)):
                            return int(data[key])
                    procs = data.get("processes") or []
                    if procs and isinstance(procs[0], dict):
                        for key in ("footprint", "phys_footprint", "dirty_size"):
                            if key in procs[0] and isinstance(procs[0][key], (int, float)):
                                return int(procs[0][key])
        except Exception:
            pass
    if HAS_VMMAP:
        try:
            res = subprocess.run(
                ["vmmap", "-summary", str(pid)],
                capture_output=True,
                text=True,
                timeout=3,
            )
            if res.returncode == 0:
                m = re.search(r"Physical footprint:\s+([0-9.]+)([KMG]?)", res.stdout)
                if m:
                    val = float(m.group(1))
                    unit = m.group(2)
                    mult = {"": 1, "K": 1024, "M": 1024**2, "G": 1024**3}.get(unit, 1)
                    return int(val * mult)
        except Exception:
            pass
    return fallback_rss_bytes


def snapshot_process_group(root_pid: int, baseline_webkit_pids: set):
    procs = list_all_processes()
    by_pid = {p[0]: p for p in procs}
    if root_pid not in by_pid:
        raise RuntimeError(f"受测 vPaste 进程 (PID={root_pid}) 已意外退出")

    # 1. 递归收集父子进程树
    selected = {root_pid}
    changed = True
    while changed:
        changed = False
        for pid, ppid, _, _ in procs:
            if ppid in selected and pid not in selected:
                selected.add(pid)
                changed = True

    # 2. 补充收集启动后新派生且不在系统基线中的 WebKit XPC 进程 (WebContent / Networking / GPU)
    for pid, _, _, comm in procs:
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
        _, _, rss_b, comm = by_pid[pid]
        role = "host" if pid == root_pid else "other"
        for token, rname in WEBKIT_ROLES:
            if token in comm:
                role = rname
                break
        fp = physical_footprint_bytes(pid, rss_b)
        by_role[role] = by_role.get(role, 0) + fp
        if pid == root_pid:
            host_bytes += fp
        elif role.startswith("webkit:"):
            webkit_bytes += fp
            webkit_count += 1
        rows.append(
            {
                "pid": pid,
                "comm": comm,
                "role": role,
                "physicalFootprintBytes": fp,
                "rssBytes": rss_b,
            }
        )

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


def to_mib(val_bytes: float) -> float:
    return round(val_bytes / 1048576.0, 3)


def median(vals):
    if not vals:
        return 0.0
    s = sorted(vals)
    return float(s[(len(s) - 1) // 2])


def percentile(vals, pct: float):
    if not vals:
        return 0.0
    s = sorted(vals)
    idx = max(0, min(len(s) - 1, math.ceil(len(s) * pct / 100.0) - 1))
    return float(s[idx])


def ols_slope_ci95(y_vals):
    n = len(y_vals)
    if n < 3:
        return {"n": n, "df": 0, "slope": 0.0, "se": 0.0, "ci95Low": 0.0, "ci95High": 0.0}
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


# 启动前先记录系统已有 WebKit XPC PID 基线，避免将无关系统进程归入本会话
baseline_webkit_pids = {
    pid
    for pid, _, _, comm in list_all_processes()
    if any(tok in comm for tok, _ in WEBKIT_ROLES)
}

env = os.environ.copy()
env["VPASTE_PLUGIN_GATE_HARNESS"] = "1"
env["VPASTE_PLUGIN_GATE_PROFILE_DIR"] = str(profile_dir)
env["VPASTE_PLUGIN_GATE_RECLAIM_MODE"] = reclaim_mode
env["VPASTE_PLUGIN_GATE_IDLE_RECLAIM_SECS"] = str(idle_reclaim_secs)

proc = subprocess.Popen([binary_path], env=env)
ready_file = control_dir / "ready.json"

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

    ready_info = json.loads(ready_file.read_text(encoding="utf-8"))
    root_pid = proc.pid
    print(f"[Ready] PID={root_pid} FootprintMethod={FOOTPRINT_METHOD} ReclaimMode={reclaim_mode}")

    # C0: 纯原生空闲基线
    print(f"[C0] 采样纯原生空闲基线 ({baseline_secs}s @ 1Hz)...")
    send_command({"action": "ping"})
    c0_samples, c0_skipped = sample_window(root_pid, baseline_webkit_pids, baseline_secs)
    base_bytes = median([s["totalFootprintBytes"] for s in c0_samples])
    base_host_bytes = median([s["hostFootprintBytes"] for s in c0_samples])
    c0_max_wk = max((s["webkitProcessCount"] for s in c0_samples), default=0)
    print(f"[C0] Base Footprint Median = {to_mib(base_bytes)} MiB (MaxWebKitXPC={c0_max_wk})")

    # C1: 无窗逻辑执行
    print("[C1] 执行无窗文本逻辑基准 (20 轮 x 64 KiB)...")
    c1_ack = send_command({"action": "run_c1_headless", "rounds": 20, "payloadBytes": 65536})
    c1_snap = snapshot_process_group(root_pid, baseline_webkit_pids)
    c1_max_wk = c1_snap["webkitProcessCount"] if c1_snap else 0

    # C2: 单窗声明式 16 组件
    print(f"[C2] 打开单窗声明式 16 组件并采样活跃足迹 ({active_secs}s)...")
    c2_cold = send_command({"action": "open_declarative", "slot": 0, "cardCount": 50, "textBytes": 20480})
    send_command({"action": "interact_declarative", "slot": 0, "steps": 12})
    c2_samples, _ = sample_window(root_pid, baseline_webkit_pids, active_secs)
    c2_deltas = [s["totalFootprintBytes"] - base_bytes for s in c2_samples]
    c2_delta_p95 = percentile(c2_deltas, 95)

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

    # 无障碍焦点环与中文 IME 组合态
    a11y_ack = send_command({"action": "run_a11y_ime_check", "slot": 0})

    # C2-3W: 3 窗并发
    print("[C2-3W] 打开第 2、3 声明式窗实测并发足迹...")
    c2_w2 = send_command({"action": "open_declarative", "slot": 1, "cardCount": 50, "textBytes": 20480})
    send_command({"action": "interact_declarative", "slot": 1, "steps": 6})
    time.sleep(3)
    snap_2w = snapshot_process_group(root_pid, baseline_webkit_pids)
    delta_2w = (snap_2w["totalFootprintBytes"] - base_bytes) if snap_2w else 0.0

    c2_w3 = send_command({"action": "open_declarative", "slot": 2, "cardCount": 50, "textBytes": 20480})
    send_command({"action": "interact_declarative", "slot": 2, "steps": 6})
    c2_3w_samples, _ = sample_window(root_pid, baseline_webkit_pids, 12)
    c2_3w_p95 = percentile([s["totalFootprintBytes"] - base_bytes for s in c2_3w_samples], 95)
    marginal_avg = (c2_3w_p95 - c2_delta_p95) / 2.0

    # C2 关窗 0/5/15/30/60s 残差曲线
    checkpoints = sorted({0, 5, 15, 30, post_close_wait})
    c2_close = send_command({"action": "close_window", "all": True})
    c2_residual = {}
    t_close = time.monotonic()
    for cp in checkpoints:
        wait = cp - (time.monotonic() - t_close)
        if wait > 0:
            time.sleep(wait)
        snap = snapshot_process_group(root_pid, baseline_webkit_pids)
        c2_residual[f"t{cp}s"] = {
            "seconds": cp,
            "deltaMiB": to_mib(snap["totalFootprintBytes"] - base_bytes) if snap else None,
            "webkitProcessCount": snap["webkitProcessCount"] if snap else None,
            "byRoleBytes": snap["byRoleBytes"] if snap else None,
        }

    # C3: 32 MiB/40MP 离线画布
    print("[C3] 打开 32 MiB/40MP 离线画布并采样活跃足迹与导出回落...")
    c3_open = send_command({"action": "open_canvas_c3", "width": 8000, "height": 5000, "previewMaxEdge": 2048}, timeout_s=35)
    c3_samples, _ = sample_window(root_pid, baseline_webkit_pids, 12)
    c3_wk_p95 = percentile([s["webkitFootprintBytes"] for s in c3_samples], 95)
    c3_total_p95 = percentile([s["totalFootprintBytes"] - base_bytes for s in c3_samples], 95)

    c3_export = send_command({"action": "export_canvas_c3", "width": 8000, "height": 5000}, timeout_s=40)
    time.sleep(5)
    c3_post_exp = snapshot_process_group(root_pid, baseline_webkit_pids)
    c3_host_delta_5s = (c3_post_exp["hostFootprintBytes"] - base_host_bytes) if c3_post_exp else 0.0

    c3_close = send_command({"action": "close_window"})
    c3_residual = {}
    t_c3_close = time.monotonic()
    for cp in checkpoints:
        wait = cp - (time.monotonic() - t_c3_close)
        if wait > 0:
            time.sleep(wait)
        snap = snapshot_process_group(root_pid, baseline_webkit_pids)
        c3_residual[f"t{cp}s"] = {
            "seconds": cp,
            "deltaMiB": to_mib(snap["totalFootprintBytes"] - base_bytes) if snap else None,
            "webkitProcessCount": snap["webkitProcessCount"] if snap else None,
            "byRoleBytes": snap["byRoleBytes"] if snap else None,
        }

    # C4: 50 轮开闭压测
    print(f"[C4] 执行连续 {cycle_rounds} 轮开闭压测...")
    c4_rounds = []
    warm_ready = []
    for r in range(1, cycle_rounds + 1):
        oa = send_command({"action": "open_declarative", "slot": 0, "cardCount": 50, "textBytes": 20480})
        send_command({"action": "interact_declarative", "slot": 0, "steps": 4})
        send_command({"action": "close_window", "slot": 0})
        time.sleep(0.6)
        snap = snapshot_process_group(root_pid, baseline_webkit_pids)
        rms = float(oa["data"]["createToReadyMs"])
        if r >= 2:
            warm_ready.append(rms)
        c4_rounds.append(
            {
                "round": r,
                "reused": bool(oa["data"]["reused"]),
                "createToReadyMs": rms,
                "deltaMiB": to_mib(snap["totalFootprintBytes"] - base_bytes) if snap else 0.0,
                "webkitProcessCount": snap["webkitProcessCount"] if snap else 0,
            }
        )

    tail = c4_rounds[-min(10, len(c4_rounds)) :]
    c4_reg = ols_slope_ci95([x["deltaMiB"] for x in tail])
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
    "c0_zero_webview": {"threshold": "0 WebKit XPC", "observed": str(c0_max_wk), "pass": c0_max_wk == 0},
    "c1_headless_zero_webview": {"threshold": "0 WebKit XPC", "observed": str(c1_max_wk), "pass": c1_max_wk == 0},
    "c2_single_window_active_delta_p95": {
        "threshold": "<= 40 MiB",
        "observed": f"{to_mib(c2_delta_p95)} MiB",
        "pass": to_mib(c2_delta_p95) <= 40.0,
    },
    "c2_warm_ready_p95": {
        "threshold": "<= 150 ms",
        "observed": f"{warm_p95} ms (P50={warm_p50} ms, Cold={c2_cold['data']['createToReadyMs']} ms)",
        "pass": warm_p95 <= 150.0,
    },
    "c2_3w_total_delta_p95": {
        "threshold": "<= 90 MiB",
        "observed": f"{to_mib(c2_3w_p95)} MiB",
        "pass": to_mib(c2_3w_p95) <= 90.0,
    },
    "c2_3w_marginal_per_window": {
        "threshold": "<= 25 MiB/窗",
        "observed": f"{to_mib(marginal_avg)} MiB/窗",
        "pass": to_mib(marginal_avg) <= 25.0,
    },
    "c3_canvas_webview_p95": {
        "threshold": "<= 80 MiB",
        "observed": f"{to_mib(c3_wk_p95)} MiB (TotalDeltaP95={to_mib(c3_total_p95)} MiB)",
        "pass": to_mib(c3_wk_p95) <= 80.0,
    },
    "c3_host_reclaim_after_export_5s": {
        "threshold": "<= +5 MiB",
        "observed": f"{to_mib(c3_host_delta_5s)} MiB",
        "pass": to_mib(c3_host_delta_5s) <= 5.0,
    },
    "c2_post_close_60s_residual": {
        "threshold": "<= 10 MiB",
        "observed": f"{c2_res_60} MiB",
        "pass": c2_res_60 is not None and c2_res_60 <= 10.0,
    },
    "c3_post_close_60s_residual": {
        "threshold": "<= 10 MiB",
        "observed": f"{c3_res_60} MiB",
        "pass": c3_res_60 is not None and c3_res_60 <= 10.0,
    },
    "c4_50round_slope_and_ci95": {
        "threshold": "slope <= +0.1 MiB/轮 AND 95% CI low <= 0",
        "observed": f"slope={c4_reg['slope']} MiB/轮, CI95=[{c4_reg['ci95Low']}, {c4_reg['ci95High']}]",
        "pass": c4_reg["slope"] <= 0.1 and c4_reg["ci95Low"] <= 0.0,
    },
    "security_zero_outbound_and_isolation": {
        "threshold": "0 connections, 0 bytes outbound, 100% blocked",
        "observed": f"conn={canary_state['connections']}, bytes={canary_state['bytes']}, blockedNav={sec_ack['data']['hostCountersDelta']['blockedNavigations']}, blockedNewWin={sec_ack['data']['hostCountersDelta']['blockedNewWindows']}, blockedInvoke={sec_ack['data']['hostCountersDelta'].get('blockedTauriInvokes', 0)}, rejBridge={sec_ack['data']['hostCountersDelta']['rejectedBridgeMessages']}",
        "pass": zero_outbound_pass,
    },
    "a11y_keyboard_and_ime": {
        "threshold": "Focus loop 100%, IME Enter blocked during composition, Esc captured",
        "observed": f"focus={a11y_ack['data']['focusVisitedCount']}/{a11y_ack['data']['focusableCount']}, imeBlocked={a11y_ack['data']['imePrematureSubmitBlocked']}, esc={a11y_ack['data']['escCaptured']}",
        "pass": a11y_pass,
    },
}

failed = [k for k, v in gates.items() if not v["pass"]]
overall_pass = len(failed) == 0
if overall_pass:
    advice = f"当前策略 ({reclaim_mode}) 全部 13 项预注册红线 PASS，可直接作为 macOS M2 正式基线（Level 1 达标）。"
elif not gates["security_zero_outbound_and_isolation"]["pass"] or not gates["c0_zero_webview"]["pass"]:
    advice = "触发一票否决安全或日常零感红线，须先修复隔离边界后再复测。"
elif not gates["c2_post_close_60s_residual"]["pass"] or not gates["c3_post_close_60s_residual"]["pass"] or not gates["c4_50round_slope_and_ci95"]["pass"]:
    advice = "60s 残差或 50 轮斜率超标：先对比 Level 2 (--reclaim-mode idle-30s)；若仍 >10 MiB 则升级 Level 4（独立 XPC Service / Helper Process 回收）。"
else:
    advice = f"存在未通过门禁项 ({', '.join(failed)})，请按详细指标评估 D8 Level 2–4 缓解方案。"

report = {
    "schemaVersion": "m0-pr4-webview-gate-v1",
    "generatedAtUtc": datetime.now(timezone.utc).isoformat(),
    "platform": "macos",
    "os": platform.platform(),
    "arch": platform.machine(),
    "footprintMethod": FOOTPRINT_METHOD,
    "gitSha": git_sha,
    "binaryPath": binary_path,
    "binarySha256": sha256_file(binary_path),
    "reclaimMode": reclaim_mode,
    "overallPass": overall_pass,
    "failedGates": failed,
    "mitigationRecommendation": advice,
    "gates": gates,
    "metrics": {
        "c0": {"baseFootprintMiB": to_mib(base_bytes), "baseHostMiB": to_mib(base_host_bytes), "maxWebKitXpc": c0_max_wk, "skippedChurn": c0_skipped},
        "c1": {"workload": c1_ack["data"], "webkitProcessCount": c1_max_wk},
        "c2": {"coldReadyMs": c2_cold["data"]["createToReadyMs"], "warmReadyP50Ms": warm_p50, "warmReadyP95Ms": warm_p95, "activeDeltaP95MiB": to_mib(c2_delta_p95), "closeAck": c2_close["data"], "residualCurve": c2_residual},
        "c2_3w": {"twoWindowDeltaMiB": to_mib(delta_2w), "threeWindowDeltaP95MiB": to_mib(c2_3w_p95), "marginalAvgMiB": to_mib(marginal_avg)},
        "c3": {"open": c3_open["data"], "webkitP95MiB": to_mib(c3_wk_p95), "totalDeltaP95MiB": to_mib(c3_total_p95), "export": c3_export["data"], "hostDeltaAfterExport5sMiB": to_mib(c3_host_delta_5s), "closeAck": c3_close["data"], "residualCurve": c3_residual},
        "c4": {"totalRounds": cycle_rounds, "tailRegression": c4_reg, "rounds": c4_rounds},
        "security": {"canaryConnections": canary_state["connections"], "canaryBytes": canary_state["bytes"], "adversarial": sec_ack["data"]},
        "a11yIme": a11y_ack["data"],
        "finalHostState": final_state["data"],
    },
}

(output_dir / "report.json").write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")

md = [
    "# vPaste 3.0.0 M0-PR4 macOS Release 受限 WKWebView 门禁实测报告",
    "",
    f"- **生成时间 (UTC)**：{report['generatedAtUtc']}",
    f"- **系统 / 架构**：{report['os']} ({report['arch']})",
    f"- **物理足迹口径**：`{FOOTPRINT_METHOD}`",
    f"- **Git SHA**：`{git_sha}`",
    f"- **回收策略**：`{reclaim_mode}`",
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
print(f"macOS 实测完成！总判定: {'PASS' if overall_pass else 'FAIL (' + ', '.join(failed) + ')'}")
print(f"JSON 报告 : {output_dir / 'report.json'}")
print(f"MD 报告   : {output_dir / 'report.md'}")
print(f"缓解建议  : {advice}")
print("=================================================================")
PYEOF
