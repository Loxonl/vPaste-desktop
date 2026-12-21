// @ts-check
/** P38 (研究 A07) and checkpoint B: "为什么找不到这个工具" uses the picker's own judgement. */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { picker, reduce, rows, entries } from "../src/picker.js";
import "../src/recommend.js";
import { whyNot } from "../src/diagnose.js";
import { applicability, CATEGORY } from "../src/applicable.js";
import { renderPicker } from "../src/render-personal.js";

const FX = JSON.parse(readFileSync(new URL("./fixtures/personal.json", import.meta.url), "utf8"));
const TEXT = { summary: "已选中文本 · 12 字", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);
/** The 30 tools plus three host facts the demo library lacks. */
const CAT = [...FX.thirty,
  { ...FX.thirty[3], install: "i-mac", id: "example.maconly", name: "仅苹果", platforms: ["macos"] },
  { ...FX.thirty[3], install: "i-cfg", id: "example.needcfg", name: "待配置", configured: false },
  { ...FX.thirty[3], install: "i-deny", id: "example.denied", name: "受限工具", denied: "管理设置不允许" }];
const PRESETS = [{ id: 9, install: "i-tidy", name: "旧版用法", state: /** @type {const} */ ("check") }];
const open = (/** @type {any} */ input = TEXT, /** @type {any} */ extra = {}) => picker(input, "windows", CAT, { presets: PRESETS, ...extra });
const codes = (/** @type {any} */ d) => d.groups.map((/** @type {any} */ g) => g.code);

test("every category the task names is told apart", () => {
  const d = whyNot(run(open(), [{ type: "type", query: "xyz-没有这个" }]));
  for (const c of ["type", "platform", "config", "deps", "revoked", "disabled", "permission", "preset", "query"]) assert.ok(codes(d).includes(c), c);
  assert.deepEqual(codes(whyNot(open({ ...TEXT, expired: true }))).slice(0, 1), ["expired"]);
  const files = whyNot(open({ summary: "已选中文件 · 150 项", kind: "files", origin: "selection", count: 150 }));
  assert.ok(codes(files).includes("limit"));
  assert.match(JSON.stringify(files), /一次最多 100 个文件，这次是 150 个/);
});

test("the explanation and the run use one judgement", () => {
  for (const input of [TEXT, { ...TEXT, expired: true }, { summary: "x", kind: "files", origin: "selection", count: 3 }]) {
    const s = open(input);
    for (const r of entries(s)) {
      const real = applicability(r.script, s.input, s.platform).filter((x) => x.code !== "type");
      assert.equal(r.usable, real.length === 0 && (!r.preset || r.preset.state === "ok"), r.key);
    }
    const d = whyNot(s);
    const listed = new Set(d.groups.filter((g) => g.code !== "type").flatMap((g) => g.items.map((i) => i.key)));
    assert.deepEqual([...listed].sort(), entries(s).filter((r) => !r.usable).map((r) => r.key).sort());
  }
});

test("only kinds, counts and reasons; a paused or excluded source is not looked at", () => {
  const secret = { summary: "已选中文本 · 客户张三的合同 /Users/x/合同.docx", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("temporary") };
  const s = run(open(secret), [{ type: "why" }]);
  const html = renderPicker(s);
  const box = html.slice(html.indexOf("cs-why-box"));
  assert.match(box, /来源已暂停或被排除：只按类型判断，没有读取内容/);
  assert.doesNotMatch(box, /张三|合同|\/Users/);
  assert.deepEqual(s.outbound, [], "no probing");
});

test("actions open things only; returning re-validates and never runs or reads a new selection", () => {
  let s = run(open(), [{ type: "type", query: "翻译" }, { type: "why" }]);
  const acts = whyNot(s).actions.map((a) => a.act);
  for (const a of ["clearSearch", "showAll", "goConfig", "recheck", "reselect"]) assert.ok(acts.includes(a), a);
  s = run(s, [{ type: "diag", name: "recheck" }, { type: "deps", missing: { "example.translate": [] } }]);
  assert.deepEqual(s.outbound, [{ recheck: true }]);
  assert.ok(rows(s).usable.some((r) => r.key === "i-tr"), "re-validated after the host's answer");
  assert.equal(s.launched.length, 0, "nothing ran");
  s = run(s, [{ type: "diag", name: "goConfig", arg: "i-cfg" }, { type: "diag", name: "clearSearch" }]);
  assert.deepEqual(s.outbound.at(-1), { to: "settings", install: "i-cfg" });
  assert.equal(s.query, "");
  const back = run(s, [{ type: "diag", name: "reselect" }]);
  assert.equal(back.open, false);
  assert.deepEqual(back.outbound.at(-1), { to: "source" });
  assert.equal(back.launched.length, 0);
});

test("ignoring a wrong recommendation keeps the search and the input; nothing is learned", () => {
  let s = open(TEXT, { recommend: true, features: FX.recommend.thirty.url });
  assert.equal(rows(s).usable[0].key, "i-url");
  s = run(s, [{ type: "why" }, { type: "diag", name: "showAll" }]);
  assert.notEqual(rows(s).usable[0].key, "i-url");
  assert.equal(s.input, TEXT);
  assert.deepEqual(s.outbound, [], "no upload, no learning record");
});

test("checkpoint B: a missed recommendation is still found; nothing unusable can be run around the rules", () => {
  let s = open(TEXT, { recommend: true, features: FX.recommend.thirty.url });
  s = run(s, [{ type: "type", query: "去重" }]);
  assert.equal(rows(s).usable[0].key, "i-dedupe", "found by search although not recommended");
  for (const k of ["i-off", "i-rev", "i-tr", "i-mac", "i-cfg", "i-deny", "preset:9"]) {
    let t = run(open(), [{ type: "pin", key: k, on: true }, { type: "alias", key: k, alias: `x${k}` }, { type: "type", query: `x${k}` }, { type: "why" }]);
    for (const a of whyNot(t).actions) t = run(t, [{ type: "diag", name: a.act === "reselect" ? "showAll" : a.act, arg: a.arg }]);
    t = run(t, [{ type: "toggleUnavailable" }, { type: "focusRow", key: k }, { type: "key", key: "Enter" }]);
    assert.equal(t.launched.length, 0, k);
  }
});

test("the same copy on every platform (checkpoint B table)", () => {
  const win = whyNot(open()), mac = whyNot(picker(TEXT, "macos", CAT.map((c) => ({ ...c, platforms: c.install === "i-mac" ? ["windows"] : c.platforms })), { presets: PRESETS }));
  assert.deepEqual(win, mac);
  assert.equal(Object.keys(CATEGORY).length, 11);
});
