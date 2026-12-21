// @ts-check
// P10-06: catalog/tests/upgrade_table.rs starts every scenario from the same install and does
// one thing (update, an interrupted switch, a mismatched download, a revocation before or
// after, rollback, both versions revoked, an expired catalog, a user-disabled script, a damaged
// package, a rotated catalog key). For each, the page gets the host's row and must show the
// active version, hold it back exactly when the host would, name a way back when it does, and
// list what waits for the user.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { library, blocked } from "../src/library.js";
import { renderLibrary } from "../src/render-library.js";

const CASES = JSON.parse(readFileSync(new URL("./fixtures/upgrade-table.json", import.meta.url), "utf8"));
/** @param {any} c */
const page = (c) => library({ installs: [c.after], catalog: c.page.catalog, now: c.page.now, lastCheck: c.page.lastCheck, platform: c.page.platform });

test("the table covers the agreed scenarios", () => {
  assert.equal(CASES.length, 12);
  for (const w of ["更新到", "中断", "不符", "确认期间", "更新后新版被撤回", "回退", "都被撤回", "过期", "禁用", "损坏", "轮换"])
    assert.ok(CASES.some((/** @type {any} */ c) => c.name.includes(w)), w);
});

test("after every outcome the page shows the version, the host's verdict and the way back", () => {
  for (const c of CASES) {
    const s = page(c), r = c.after, html = renderLibrary(s);
    assert.ok(html.includes(`版本 ${r.version}`), `${c.name}: version`);
    assert.equal(blocked(s, r) === null, r.hostStart === null, `${c.name}: page ${blocked(s, r)} host ${r.hostStart}`);
    if (r.hostStart !== null) assert.ok(html.includes(`恢复：${r.recovery}`), `${c.name}: way back`);
    else assert.ok(!html.includes("恢复："), `${c.name}: no way back on a usable row`);
    for (const p of r.pending) assert.ok(html.includes(p), `${c.name}: pending ${p}`);
    for (const u of r.unbound) assert.ok(html.includes(u), `${c.name}: unbound ${u}`);
  }
});

test("a refused switch keeps the old version and asks for nothing new", () => {
  for (const c of CASES.filter((/** @type {any} */ c) => c.action.startsWith("拒绝") && c.after.version === "1.0.0")) {
    assert.deepEqual(c.after.pending, [], c.name);
    assert.ok(!renderLibrary(page(c)).includes("待确认权限"), c.name);
  }
});
