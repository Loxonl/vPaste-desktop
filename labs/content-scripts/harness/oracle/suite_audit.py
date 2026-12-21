#!/usr/bin/env python3
"""P29-04: what each suite really ran, from its own log (cs-entry.sh writes <suite>.log).

For every suite it lists executions, distinct test identities (Rust: test binary + test name;
UI: file-less node test name), ignored tests and identities seen twice, then the overlap of
each extended suite with the default Rust suite and the UI suite. Overlapping counts are never
added: the union line is computed on identities, and a child-mode rerun of a default test is
counted as a second execution of the same identity, not as a new test.

Usage: python3 harness/oracle/suite_audit.py <report-dir>   (e.g. runs/p28)
"""
import collections
import os
import re
import sys

RUN = re.compile(r"^\s+Running (?:unittests )?(\S+) \(.*?/deps/([A-Za-z0-9_\-]+?)-[0-9a-f]+\)")
DOC = re.compile(r"^\s+Doc-tests (\S+)")
TEST = re.compile(r"^test (.+?) \.\.\. (ok|ignored|FAILED)")
UI_OK = re.compile(r"^\s*✔ (.*?)(?: \([0-9.]+m?s\))?$")
UI_FAIL = re.compile(r"^\s*✖ (.*?)(?: \([0-9.]+m?s\))?$")


def rust(path):
    ran, ignored, failed = [], [], []
    binary = "?"
    for line in open(path, encoding="utf-8", errors="replace"):
        m = RUN.match(line)
        if m:
            binary = m.group(2)
            continue
        m = DOC.match(line)
        if m:
            binary = "doc:" + m.group(1)
            continue
        m = TEST.match(line)
        if m:
            ident = f"{binary}::{m.group(1)}"
            {"ok": ran, "ignored": ignored, "FAILED": failed}[m.group(2)].append(ident)
    return ran, ignored, failed


def ui(path):
    ran, failed = [], []
    for line in open(path, encoding="utf-8", errors="replace"):
        if "failing tests" in line:
            break
        m = UI_OK.match(line)
        if m:
            ran.append("ui::" + m.group(1))
            continue
        m = UI_FAIL.match(line)
        if m:
            failed.append("ui::" + m.group(1))
    return ran, [], failed


def main():
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    d = sys.argv[1]
    suites = {}
    for name in ["default", "child", "race", "author", "catalog", "day", "ui"]:
        p = os.path.join(d, f"{name}.log")
        if not os.path.exists(p):
            continue
        if name == "ui":
            suites[name] = ui(p)
        else:
            r = rust(p)
            # race and author also run some UI files after the Rust part
            u = ui(p) if name in ("race", "author") else ([], [], [])
            suites[name] = (r[0] + u[0], r[1], r[2] + u[2])
    default = set(suites.get("default", ([], [], []))[0])
    default_ignored = set(suites.get("default", ([], [], []))[1])
    uiset = set(suites.get("ui", ([], [], []))[0])
    print("套件\t执行\t不同测试\t同名重复\t忽略\t失败\t其中属默认 Rust\t其中属界面\t其中默认里被忽略\t新身份")
    union = set()
    for name, (ran, ign, fail) in suites.items():
        ids = set(ran)
        dup = sum(c - 1 for c in collections.Counter(ran).values() if c > 1)
        in_def = len(ids & default)
        in_ui = len(ids & uiset)
        in_ign = len(ids & default_ignored)
        new = len(ids - default - uiset - default_ignored)
        union |= ids
        print(f"{name}\t{len(ran)}\t{len(ids)}\t{dup}\t{len(ign)}\t{len(fail)}\t{in_def}\t{in_ui}\t{in_ign}\t{new}")
    print(f"合计（按身份去重）\t-\t{len(union)}\t-\t-\t-\t{len(union & default)}\t{len(union & uiset)}\t{len(union & default_ignored)}\t{len(union - default - uiset - default_ignored)}")
    never = sorted(default_ignored - union)
    print(f"默认里被忽略且任何套件都没有执行的测试\t{len(never)}")
    for t in never:
        print(f"  {t}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
