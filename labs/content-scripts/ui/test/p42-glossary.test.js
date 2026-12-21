// @ts-check
/** P42 (研究 A10) and checkpoint C on the glossary page. */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { glossaryPage, reduce, replace, validate, parseRows } from "../src/glossary.js";
import { renderGlossary } from "../src/render-personal.js";

const GX = JSON.parse(readFileSync(new URL("./fixtures/glossary.json", import.meta.url), "utf8"));
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);
const T = [
  { id: 1, name: "合成术语", entries: [{ from: "上下文窗口", to: "context window" }], revision: 1 },
  { id: 2, name: "品牌名称", entries: [{ from: "vpaste", to: "vPaste" }], revision: 1 },
  { id: 3, name: "固定替换", entries: [{ from: "周会", to: "周例会" }, { from: "发周报", to: "提交周报" }], revision: 1 },
];
const B = [{ g: 3, kind: /** @type {const} */ ("tool"), target: "i-tidy", label: "文本整理" }, { g: 3, kind: /** @type {const} */ ("tool"), target: "i-dedupe", label: "按行去重" }, { g: 3, kind: /** @type {const} */ ("preset"), target: "1", label: "常用动作“会议纪要”" }];

test("same rules as the host: the JS preview equals the host's real result", () => {
  let t = GX.scriptOutput;
  for (const g of T) t = /** @type {any} */ (replace(g.entries, t)).text;
  assert.equal(t, GX.final);
  assert.equal(/** @type {any} */ (replace([{ from: "甲", to: "乙" }, { from: "乙", to: "丙" }], "甲乙")).text, "乙丙");
  assert.equal(/** @type {any} */ (replace([{ from: "云", to: "C" }, { from: "云端", to: "CS" }], "云端云")).text, "CSC");
  assert.equal(/** @type {any} */ (replace([{ from: "👍", to: "赞" }], "好👍🏽")).text, "好赞🏽");
  assert.equal(validate([{ from: "", to: "x" }]).ok, false);
  assert.deepEqual(parseRows("周会 =>\na => b"), [{ from: "周会", to: "" }, { from: "a", to: "b" }]);
  assert.equal(replace([{ from: "a", to: "x".repeat(900) }], "a".repeat(300)).ok, false, "growth refused, nothing partial");
});

test("create, edit, search, preview, copy; errors keep the editor open", () => {
  let s = run(glossaryPage({ tables: T, bindings: B }), [{ type: "add" }, { type: "field", key: "name", value: "新表" }, { type: "field", key: "rows", value: "a => b\na => c" }, { type: "save" }]);
  assert.equal(s.editing?.error, "原文“a”重复出现");
  s = run(s, [{ type: "field", key: "rows", value: "a => b\n删我 =>" }, { type: "save" }]);
  assert.match(String(s.notice), /1 条的替换为空/);
  s = run(s, [{ type: "search", query: "context" }]);
  assert.match(renderGlossary(s), /合成术语/);
  assert.doesNotMatch(renderGlossary(s), /品牌名称/);
  s = run(s, [{ type: "search", query: "" }, { type: "preview", id: 3, text: "周会，发周报" }, { type: "copy", id: 3 }]);
  assert.match(renderGlossary(s), /替换 2 处后/);
  assert.equal(s.tables.at(-1)?.name, "固定替换（副本）");
  assert.match(renderGlossary(s), /脚本读不到词表/);
});

test("checkpoint C: shared by two tools, unbinding one keeps the rest, delete shows its impact", () => {
  let s = glossaryPage({ tables: T, bindings: B });
  assert.match(renderGlossary(s), /绑定：文本整理.*按行去重.*会议纪要/s);
  s = run(s, [{ type: "unbind", g: 3, kind: "tool", target: "i-dedupe" }]);
  assert.deepEqual(s.bindings.map((b) => b.label), ["文本整理", "常用动作“会议纪要”"]);
  s = run(s, [{ type: "askDelete", id: 3 }]);
  assert.match(renderGlossary(s), /删除后这些绑定会一起解除：文本整理、常用动作“会议纪要”/);
  // A binding added while the dialog was open: the delete asks again.
  s = run(s, [{ type: "bind", g: 3, kind: "tool", target: "i-blank", label: "合并空行" }, { type: "delete", id: 3 }]);
  assert.equal(s.tables.length, 3);
  assert.match(String(s.notice), /再次确认/);
  s = run(s, [{ type: "delete", id: 3 }]);
  assert.equal(s.tables.length, 2);
  assert.equal(s.bindings.length, 0);
});

test("the script's view: no glossary, no storage", () => {
  assert.equal(GX.ctxKeys, "undefined|undefined|input,platform,settings");
});
