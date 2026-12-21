#!/usr/bin/env python3
"""P29-02: an independent result checker for the three P14 risks.

It does not reuse the host's code or its expected outputs. It runs the replay entry
(harness/risks.sh) with CS_RISK_KEEP set, so every case leaves a copy of its history library
taken right after the run and before any recovery. It then reads that library with Python's
own sqlite3, derives the recovery reading itself from the raw rows, and checks the library,
the adapter counts and what the user is told against expectations written here from the
task book's handling principles (P15-P30, "已确定的处理原则") and design 05-core C3/C5, 15:

  - an intent that is not durably written blocks the handover: adapter calls 0, no action
    row that claims the action was handed over or happened;
  - a copy that happened while the final status could not be written keeps the known
    success in the session and says the record was not saved; after a restart only durable
    evidence counts, so the task reads "uncertain" and no rerun is offered;
  - a permit that never left (only the start commit is durable) reads "original only" and
    may be rerun;
  - two ordinary runs in one library keep two originals, two markers and two tasks under
    two distinct host-random run ids (32 lowercase hex, not the P14 fixture constant).

Usage: python3 harness/oracle/check_risks.py [--seed N] [--risks-log FILE]
Exit 0 when every check holds, 1 when any fails, 2 when the replay could not run.
Only standard library modules are used.
"""
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile

LAB = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
P14_FIXED_RUN_ID = "1" * 32  # the constant P14 used for every run (risk R1)
HEX32 = re.compile(r"^[0-9a-f]{32}$")
HANDED_OVER = {"pending", "accepted", "unknown", "failed"}  # states that say the action left


def run_replay(keep, seed, log):
    env = dict(os.environ, CS_RISK_KEEP=keep, CS_RISK_SEED=str(seed))
    p = subprocess.run(["bash", os.path.join(LAB, "harness", "risks.sh"), "all", str(seed)],
                       cwd=LAB, env=env, capture_output=True, text=True)
    out = p.stdout + p.stderr
    if log:
        with open(log, "w") as f:
            f.write(out)
    cases = {}
    for line in out.splitlines():
        if line.startswith("RISK\t"):
            obj = json.loads(line.split("\t", 1)[1])
            cases[obj["case"]] = obj
    return p.returncode, cases


def rows(keep, case):
    db = os.path.join(keep, case, "history.sqlite")
    if not os.path.exists(db):
        return None
    c = sqlite3.connect(db)
    c.row_factory = sqlite3.Row
    r = {
        "records": c.execute("SELECT count(*) FROM records").fetchone()[0],
        "markers": [x[0] for x in c.execute("SELECT run_id FROM start_markers ORDER BY run_id")],
        "tasks": [dict(x) for x in c.execute("SELECT run_id, status, end_code, stage, unsaved_result FROM task_journal ORDER BY run_id")],
        "actions": [dict(x) for x in c.execute("SELECT run_id, request, kind, state FROM action_journal ORDER BY run_id, request")],
    }
    c.close()
    return r


def own_reading(task, actions):
    """The recovery reading derived here from the raw rows (design 15 and P18 principles)."""
    mine = [a for a in actions if a["run_id"] == task["run_id"]]
    done = task["status"] == "done"
    never_ran = task["stage"] == "approved" and not mine
    if done and task["end_code"] == "OK":
        return "明确成功", False
    if never_ran:
        return "仅保存原文", True
    if done:
        return "明确失败", False
    return "不确定", False


class Checks:
    def __init__(self):
        self.lines = []
        self.failed = 0

    def check(self, case, what, ok, seen):
        self.lines.append((case, what, "通过" if ok else "失败", seen))
        if not ok:
            self.failed += 1


def main():
    seed = 1
    log = None
    args = sys.argv[1:]
    while args:
        a = args.pop(0)
        if a == "--seed":
            seed = int(args.pop(0))
        elif a == "--risks-log":
            log = args.pop(0)
        else:
            print(__doc__)
            return 2
    keep = tempfile.mkdtemp(prefix="cs-oracle-")
    try:
        rc, cases = run_replay(keep, seed, log)
        if not {"R1", "R2-mail", "R2-tool", "R3a", "R3b"} <= set(cases):
            print(f"回放没有给出全部五个案例（risks.sh 退出码 {rc}，得到 {sorted(cases)}）")
            return 2
        k = Checks()

        # R1: two ordinary runs, one library, no clearing.
        r = cases["R1"]
        db = rows(keep, "R1")
        k.check("R1", "库副本存在", db is not None, keep)
        if db:
            ids = [t["run_id"] for t in db["tasks"]]
            k.check("R1", "两次运行都结束为 OK 并复制", all(re.match(r"^\d:OK/copied:", x) for x in r["runs"]) and len(r["runs"]) == 2, r["runs"])
            k.check("R1", "原文 2 条", db["records"] == 2, db["records"])
            k.check("R1", "启动标记 2 个且与任务一一对应", sorted(db["markers"]) == sorted(ids) and len(ids) == 2, db["markers"])
            k.check("R1", "两个运行号不同", len(set(ids)) == 2, ids)
            k.check("R1", "运行号是 32 位小写十六进制、非全零", all(HEX32.match(i) and set(i) != {"0"} for i in ids), ids)
            k.check("R1", "运行号不是 P14 固定常量", P14_FIXED_RUN_ID not in ids, ids)
            k.check("R1", "两个任务都已完成且无动作行", all(t["status"] == "done" and t["end_code"] == "OK" for t in db["tasks"]) and not db["actions"], db["tasks"])

        # R2: the intent cannot be written before the handover.
        for case, adapter in (("R2-mail", 1), ("R2-tool", 2)):
            r = cases[case]
            db = rows(keep, case)
            calls = r["adapterCalls"]
            k.check(case, "适配器调用为 0", calls[adapter] == 0, calls)
            k.check(case, "未调用其他适配器", sum(calls) == 0, calls)
            if case == "R2-mail":
                k.check(case, "邮件服务收到 0 封", r["mailReceived"] == 0, r["mailReceived"])
            else:
                k.check(case, "工具收到 0 次", r["toolReceived"] == 0, r["toolReceived"])
            k.check(case, "结束码不是 OK（本次委托被阻止）", r["end"] != "OK", r["end"])
            k.check(case, "用户看到的效果里没有已受理或待核实", not any(e in ("accepted", "unknown") for e in r["effects"]), r["effects"])
            if db:
                left = [a for a in db["actions"] if a["state"] in HANDED_OVER]
                k.check(case, "库里没有声称已交出的动作行", not left, db["actions"])
                for t in db["tasks"]:
                    reading, _ = own_reading(t, db["actions"])
                    k.check(case, "独立推导的恢复读数不是明确成功", reading != "明确成功", reading)

        # R3a: the lock is taken right after the start commit: the permit must not leave.
        r = cases["R3a"]
        db = rows(keep, "R3a")
        # The fake clipboard starts with other text; the run's own result must not be there.
        k.check("R3a", "剪贴板没有得到本次结果", r["clipboard"] != cases["R3b"]["clipboard"] and r["clipboard"] != "", r["clipboard"])
        k.check("R3a", "没有交付", r["delivery"] == "none", r["delivery"])
        if db and db["tasks"]:
            t = db["tasks"][0]
            reading, retry = own_reading(t, db["actions"])
            k.check("R3a", "原文已耐久保存", db["records"] == 1, db["records"])
            k.check("R3a", "独立读数为仅保存原文且可重新运行", (reading, retry) == ("仅保存原文", True), (reading, retry, t))
            k.check("R3a", "实现给出的恢复读数与独立读数一致", r["recoveryView"].startswith(reading), r["recoveryView"])

        # R3b: the copy happened, the final status could not be written.
        r = cases["R3b"]
        db = rows(keep, "R3b")
        k.check("R3b", "复制已发生", r["delivery"] == "copied" and r["clipboard"] != "", (r["delivery"], r["clipboard"]))
        k.check("R3b", "会话说记录未保存", "记录未保存" in r["sessionNote"], r["sessionNote"])
        k.check("R3b", "会话没有说失败或未发生", not any(w in r["sessionNote"] for w in ("失败", "未发生", "未复制", "未产生")), r["sessionNote"])
        if db and db["tasks"]:
            t = db["tasks"][0]
            reading, retry = own_reading(t, db["actions"])
            k.check("R3b", "库里没有写成完成", t["status"] != "done", t)
            k.check("R3b", "独立读数为不确定、不提供重新运行", (reading, retry) == ("不确定", False), (reading, retry))
            k.check("R3b", "实现给出的恢复读数与独立读数一致", r["recoveryView"].startswith(reading), r["recoveryView"])
            k.check("R3b", "恢复没有说未产生结果或可重新运行", "未产生结果" not in r["recoveryView"] and "仅保存原文" not in r["recoveryView"], r["recoveryView"])

        print("案例\t检查\t结果\t实际")
        for case, what, res, seen in k.lines:
            print(f"{case}\t{what}\t{res}\t{seen}")
        print(f"合计\t{len(k.lines)} 项\t失败 {k.failed}\t种子 {seed}，risks.sh 退出码 {rc}")
        return 1 if k.failed or rc != 0 else 0
    finally:
        shutil.rmtree(keep, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
