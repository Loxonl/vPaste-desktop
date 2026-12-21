// @ts-check
/**
 * P33 (研究 02): pins, aliases and manual order in the selector (personal library on).
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { picker, reduce, rows, orderHost, sync, aliasConflict } from "../src/picker.js";
import { renderPicker } from "../src/render-personal.js";

const FX = JSON.parse(readFileSync(new URL("./fixtures/personal.json", import.meta.url), "utf8"));
const TEXT = { summary: "多行文字", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };
const PRESETS = [{ id: 1, install: "i-tidy", name: "会议纪要", state: /** @type {const} */ ("ok") }, { id: 2, install: "i-tidy", name: "保留代码缩进", state: /** @type {const} */ ("ok") }];
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);
const keys = (/** @type {any} */ s) => rows(s).usable.map((r) => r.key);

test("pins come first, presets are rows, real name and source stay visible", () => {
  let s = picker(TEXT, "windows", FX.five, { presets: PRESETS });
  assert.deepEqual(keys(s).slice(0, 3), ["i-tidy", "preset:1", "preset:2"]);
  s = run(s, [{ type: "pin", key: "preset:1", on: true }, { type: "alias", key: "preset:2", alias: "代码" }]);
  assert.equal(keys(s)[0], "preset:1");
  const html = renderPicker(s);
  assert.match(html, /别名：代码 · 常用动作 · 文本整理 · 本机创建/);
});

test("search tiers: exact alias, exact name, prefix, substring, description", () => {
  let s = picker(TEXT, "windows", FX.thirty, { presets: PRESETS });
  s = run(s, [{ type: "alias", key: "preset:2", alias: "代码" }, { type: "type", query: "代码" }]);
  const r = rows(s).usable;
  assert.equal(r[0].key, "preset:2", "exact alias first");
  assert.ok(r.some((x) => x.name === "代码缩进对齐"), "name containing the word still listed, after");
  s = run(s, [{ type: "type", query: "文本整理" }]);
  assert.deepEqual(rows(s).usable.slice(0, 2).map((x) => x.key), ["i-tidy", "i-tidy-b"], "exact name, both sources, catalog order");
});

test("an alias two rows share lists both and Enter picks nothing by itself", () => {
  let s = picker(TEXT, "windows", FX.thirty, { presets: PRESETS });
  s = run(s, [{ type: "alias", key: "i-tidy", alias: "整理" }, { type: "alias", key: "i-tidy-b", alias: "整理" }, { type: "type", query: "整理" }]);
  assert.deepEqual(aliasConflict(s).sort(), ["i-tidy", "i-tidy-b"]);
  assert.match(renderPicker(s), /别名“整理”对应 2 项，请选择其中一项/);
  s = run(s, [{ type: "key", key: "Enter" }]);
  assert.equal(s.launched.length, 0, "nothing is auto-run");
});

test("pins never make a disabled, withdrawn, unavailable or unchecked row runnable", () => {
  const presets = [...PRESETS, { id: 3, install: "i-tidy", name: "旧版用法", state: /** @type {const} */ ("check") }];
  let s = picker(TEXT, "windows", FX.thirty, { presets });
  for (const k of ["i-off", "i-rev", "i-tr", "preset:3"]) s = run(s, [{ type: "pin", key: k, on: true }]);
  const { usable, unavailable } = rows(s);
  for (const k of ["i-off", "i-rev", "i-tr", "preset:3"]) {
    assert.ok(!usable.some((r) => r.key === k), k);
    assert.ok(unavailable.some((r) => r.key === k && r.pinned), k);
  }
  s = run(s, [{ type: "toggleUnavailable" }, { type: "focusRow", key: "i-rev" }, { type: "key", key: "Enter" }]);
  assert.equal(s.launched.length, 0);
  assert.match(renderPicker(s), /该版本已撤回/);
});

test("keyboard and pointer moves, end feedback, focus follows the row", () => {
  let s = picker(TEXT, "windows", FX.five, { presets: [] });
  s = run(s, [{ type: "focusRow", key: "i-json" }, { type: "key", key: "ArrowUp", alt: true }]);
  assert.deepEqual(keys(s), ["i-tidy", "i-dedupe", "i-json", "i-blank", "i-url"]);
  assert.equal(s.focused?.key, "i-json");
  assert.equal(s.focused?.revision, s.revision, "focus moved into the new revision");
  s = run(s, [{ type: "key", key: "Home", alt: true }]);
  assert.equal(keys(s)[0], "i-json");
  s = run(s, [{ type: "key", key: "ArrowUp", alt: true }]);
  assert.equal(s.notice, "已在最前");
  s = run(s, [{ type: "drop", key: "i-json", index: 99 }]);
  assert.equal(keys(s).at(-1), "i-json");
  s = run(s, [{ type: "key", key: "End", alt: true }]);
  assert.equal(s.notice, "已在最后");
  s = run(s, [{ type: "key", key: "Enter" }]);
  assert.equal(s.launched[0].install, "i-json", "Enter acts on the focused row, not on an index");
});

test("two windows: the stale one reloads instead of overwriting", () => {
  const host = orderHost();
  let a = picker(TEXT, "windows", FX.five, { order: host.read() });
  let b = picker(TEXT, "windows", FX.five, { order: host.read() });
  a = sync(run(a, [{ type: "focusRow", key: "i-url" }, { type: "key", key: "Home", alt: true }]), host);
  assert.equal(host.read().rev, 1);
  b = sync(run(b, [{ type: "pin", key: "i-blank", on: true }]), host);
  assert.equal(b.notice, "顺序已在别处修改，已重新读取最新顺序；你刚才的调整没有覆盖它");
  assert.equal(host.read().order[0], "i-url", "A's move kept");
  assert.deepEqual(host.read().pins, [], "B's stale change not written");
  assert.equal(keys(b)[0], "i-url", "B shows the latest order");
  b = sync(run(b, [{ type: "pin", key: "i-blank", on: true }]), host);
  assert.deepEqual(host.read().pins, ["i-blank"], "after reloading, B's change goes through");
});

test("input method, repeated keys, stale rows and list jumps never trigger an old action", () => {
  let s = picker(TEXT, "windows", FX.five, { presets: PRESETS });
  s = run(s, [{ type: "focusRow", key: "i-dedupe" }, { type: "compositionStart" }, { type: "key", key: "Enter" }, { type: "compositionEnd", text: "去重" }]);
  assert.equal(s.launched.length, 0, "Enter in composition belongs to the input method");
  s = run(s, [{ type: "key", key: "Enter", up: true }, { type: "key", key: "Enter", repeat: true }]);
  assert.equal(s.launched.length, 0);
  // Focus, then the list changes (a dependency snapshot): the old focus is stale.
  s = run(s, [{ type: "focusRow", key: "i-dedupe" }, { type: "deps", missing: {} }, { type: "key", key: "Enter" }]);
  assert.equal(s.launched.length, 0, "a stale row is never acted on");
  // A reorder keeps focus on the same row's key; Enter then acts on that row.
  s = run(s, [{ type: "focusRow", key: "i-dedupe" }, { type: "drop", key: "i-url", index: 0 }, { type: "key", key: "Enter" }]);
  assert.equal(s.launched[0]?.install, "i-dedupe");
});

test("a compatible update keeps pins, aliases and place (identity is the install, not the version)", () => {
  const order = { rev: 3, order: ["i-x16", "i-join", "i-url"], pins: ["i-join"], aliases: { "i-join": "合" } };
  const before = picker(TEXT, "windows", FX.thirty, { presets: [], order });
  const updated = FX.thirty.map((/** @type {any} */ t) => (t.install === "i-join" ? { ...t, version: "1.1.0", update: undefined } : t));
  const after = picker(TEXT, "windows", updated, { presets: [], order });
  assert.deepEqual(keys(after), keys(before));
  assert.equal(keys(after)[0], "i-join");
  assert.equal(rows(run(after, [{ type: "type", query: "合" }])).usable[0].key, "i-join");
});
