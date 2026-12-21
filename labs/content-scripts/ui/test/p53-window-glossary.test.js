// @ts-check
/** P53 (decision 2026-12-20): the result window never applies a glossary to a derived step and says so; a
 * step request carries only the chosen text; two windows with the same name never take each other's answers. */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resultWindow, reduce, menu, NO_GLOSSARY } from "../src/derived.js";
import { renderResultWindow } from "../src/render-personal.js";

const FX = JSON.parse(readFileSync(new URL("./fixtures/personal.json", import.meta.url), "utf8"));
const TOOLS = FX.thirty.filter((/** @type {any} */ t) => ["i-blank", "i-dedupe", "i-tidy"].includes(t.install));
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);

test("two windows with the same name get different step ids and refuse each other's answers", () => {
  let a = resultWindow({ id: "结果窗", text: "乙术语\n", tools: TOOLS });
  let b = resultWindow({ id: "结果窗", text: "乙术语\n", tools: TOOLS });
  a = run(a, [{ type: "open", mode: "all" }, { type: "pick", install: "i-tidy" }]);
  b = run(b, [{ type: "open", mode: "all" }, { type: "pick", install: "i-tidy" }]);
  const ra = a.outbound.at(-1).run, rb = b.outbound.at(-1).run;
  assert.notEqual(ra, rb, "same window name, same first step: the ids still differ");
  const b2 = reduce(b, { type: "host", run: ra, out: { ok: "窗口甲的结果\n" } });
  assert.equal(b2.notice, "这个结果不属于当前结果窗，已忽略");
  assert.equal(b2.revs[b2.cur], "乙术语\n");
});

test("the window says that a step applies no glossary, also for a tool with its own binding", () => {
  const tools = TOOLS.map((/** @type {any} */ t) => (t.install === "i-tidy" ? { ...t, glossaryBound: true } : t));
  let s = resultWindow({ id: "w", text: "乙术语\n", tools });
  const html = renderResultWindow(s);
  assert.ok(html.includes(NO_GLOSSARY), html);
  s = run(s, [{ type: "open", mode: "all" }]);
  const m = menu(s).find((x) => x.install === "i-tidy");
  assert.ok(m && m.usable && m.note === "不套用它绑定的词表", JSON.stringify(m));
  assert.match(renderResultWindow(s), /文本整理<\/button><span class="cs-meta"> 不套用它绑定的词表/);
  // Page, choice and the actual request agree: the request has the text and nothing else.
  s = run(s, [{ type: "pick", install: "i-tidy" }]);
  assert.deepEqual(Object.keys(s.outbound.at(-1)).sort(), ["grants", "input", "run", "temporary", "tool", "writeBack"]);
  assert.deepEqual([s.outbound.at(-1).input, s.outbound.at(-1).grants, s.outbound.at(-1).writeBack], ["乙术语\n", [], false]);
  s = reduce(s, { type: "host", run: s.outbound.at(-1).run, out: { ok: "乙术语\n" } });
  assert.equal(s.revs[s.cur], "乙术语\n");
  assert.match(renderResultWindow(s), /完成，未套用词表/);
});
