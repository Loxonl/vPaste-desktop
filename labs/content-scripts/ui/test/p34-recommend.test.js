// @ts-check
/**
 * P34 (研究 03): pinned, then recommended, then the rest; the host's judgement comes in as
 * state, categories and install -> reason (fixture written by personal/tests/fixture.rs).
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { picker, reduce, rows } from "../src/picker.js";
import "../src/recommend.js";
import { renderPicker } from "../src/render-personal.js";

const FX = JSON.parse(readFileSync(new URL("./fixtures/personal.json", import.meta.url), "utf8"));
const TEXT = { summary: "已选中文本 · 27 字", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);
const keys = (/** @type {any} */ s) => rows(s).usable.map((r) => r.key);
const open = (/** @type {"five"|"thirty"} */ lib, /** @type {string} */ input, /** @type {any} */ extra = {}) =>
  picker(TEXT, "windows", FX[lib], { recommend: true, features: FX.recommend[lib][input], ...extra });

test("no query: pinned first, then recommended with a short reason, then the rest; each once", () => {
  const s = open("five", "url", { order: { rev: 0, order: [], pins: ["i-dedupe"], aliases: {} } });
  const r = rows(s).usable;
  assert.deepEqual(r.slice(0, 2).map((x) => [x.key, x.why]), [["i-dedupe", null], ["i-url", "像一个网址"]]);
  assert.equal(new Set(keys(s)).size, keys(s).length);
  assert.deepEqual([...keys(s)].sort(), [...keys(picker(TEXT, "windows", FX.five))].sort(), "same rows, only reordered");
});

test("a query wins over the recommendation", () => {
  const s = run(open("five", "url"), [{ type: "type", query: "去重" }]);
  assert.equal(rows(s).usable[0].key, "i-dedupe");
  assert.ok(rows(s).usable.every((x) => !x.why));
});

test("an unverified copy with the same id and name, disabled and withdrawn tools are never recommended", () => {
  const s = open("thirty", "multiline");
  const rec = rows(s).usable.filter((x) => x.why).map((x) => x.key);
  assert.deepEqual(rec, ["i-tidy", "i-dedupe", "i-blank", "i-x11"]);
  for (const k of ["i-tidy-b", "i-off", "i-rev"]) assert.ok(!rec.includes(k), k);
});

test("quiet, degraded or missing features leave the plain list exactly as without them", () => {
  const plain = keys(picker(TEXT, "windows", FX.thirty));
  for (const f of [null, { state: "timeout", quiet: true, cats: [], fits: {} }, { state: "password", quiet: true, cats: [], fits: {} },
    { state: "metadataOnly", quiet: false, cats: [], fits: {} }, FX.recommend.thirty.paragraph, FX.recommend.thirty.jsonPart]) {
    assert.deepEqual(keys(picker(TEXT, "windows", FX.thirty, { recommend: true, features: f })), plain, JSON.stringify(f));
  }
});

test("recommendation off is the P33 list and the same HTML", () => {
  const off = picker(TEXT, "windows", FX.thirty, { recommend: false, features: FX.recommend.thirty.url });
  const none = picker(TEXT, "windows", FX.thirty);
  assert.deepEqual(keys(off), keys(none));
  assert.equal(renderPicker(off), renderPicker(none));
});

test("a late result never moves rows under a focused user", () => {
  let s = picker(TEXT, "windows", FX.five, { recommend: true });
  s = run(s, [{ type: "key", key: "ArrowDown" }, { type: "key", key: "ArrowDown" }]);
  const before = keys(s), focused = s.focused?.key;
  s = run(s, [{ type: "features", data: FX.recommend.five.url }]);
  assert.deepEqual(keys(s), before);
  assert.equal(s.focused?.key, focused);
  s = run(s, [{ type: "key", key: "Enter" }]);
  assert.equal(s.launched[0].install, focused);
  // Without focus the same result reorders.
  const t = run(picker(TEXT, "windows", FX.five, { recommend: true }), [{ type: "features", data: FX.recommend.five.url }]);
  assert.equal(keys(t)[0], "i-url");
});

test("features never travel with a launch and reasons never show the input", () => {
  const go = (/** @type {any} */ s) => run(s, [{ type: "focusRow", key: "i-url" }, { type: "key", key: "Enter" }]).launched.map((/** @type {any} */ l) => ({ ...l, revision: 0 }));
  assert.deepEqual(go(open("five", "url")), go(picker(TEXT, "windows", FX.five)));
  const html = renderPicker(open("five", "url"));
  assert.match(html, /推荐：像一个网址/);
  assert.ok(!html.includes("example.test") && !html.includes(FX.inputs.url.text));
  const s = run(open("five", "url"), [{ type: "ignoreRecommend" }]);
  assert.equal(keys(s)[0], "i-tidy");
});
