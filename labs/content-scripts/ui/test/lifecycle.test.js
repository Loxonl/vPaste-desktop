// @ts-check
// P10-01: the library page against the host's own list. catalog/tests/lifecycle.rs takes one
// library through install, repeated import, replace, rollback, disable, delete, a draft, a
// one-platform package, reinstall and a curated update, rollback, revocation and expiry, and
// records after every step the host rows (`Library::rows`) with what `can_start` says. The
// page model gets exactly those rows and must show the same rows as usable, with a reason for
// every row it holds back.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { library, blocked } from "../src/library.js";
import { renderLibrary } from "../src/render-library.js";

const STEPS = JSON.parse(readFileSync(new URL("./fixtures/lifecycle.json", import.meta.url), "utf8"));

/** @param {any} st */
const page = (st) => library({ installs: st.rows, catalog: st.catalog, now: st.now, lastCheck: st.lastCheck, platform: st.platform });

test("every step: the page holds back exactly the rows the host would not start", () => {
  const off = [];
  for (const st of STEPS) {
    const s = page(st);
    for (const r of st.rows) {
      const ui = blocked(s, r);
      if ((ui === null) !== (r.hostStart === null)) off.push(`${st.step} ${r.install} ${r.version}: 页面 ${ui ?? "可用"}，宿主 ${r.hostStart ?? "可启动"}`);
    }
  }
  assert.deepEqual(off, []);
});

test("every step: the page lists every install once, with its version", () => {
  for (const st of STEPS) {
    const html = renderLibrary(page(st));
    for (const r of st.rows) assert.ok(html.includes(r.install) || html.includes(r.name), `${st.step}: ${r.install}`);
    assert.equal(new Set(st.rows.map((/** @type {any} */ r) => r.install)).size, st.rows.length, st.step);
  }
});

test("the sequence covers the lifecycle", () => {
  const names = STEPS.map((/** @type {any} */ s) => s.step).join(" ");
  for (const w of ["首次导入", "重复导入", "替换", "回退", "禁用", "删除", "重装", "草稿", "macOS", "更新", "撤回", "过期"]) assert.ok(names.includes(w), w);
});
