// @ts-check
/** P40–P41: the experimental result window over the host's real step results (fixtures/chain.json). */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resultWindow, reduce, menu, edgeOk } from "../src/derived.js";
import { renderResultWindow } from "../src/render-personal.js";

const FX = JSON.parse(readFileSync(new URL("./fixtures/personal.json", import.meta.url), "utf8"));
const CH = JSON.parse(readFileSync(new URL("./fixtures/chain.json", import.meta.url), "utf8"));
const TOOLS = FX.thirty.filter((/** @type {any} */ t) => ["i-blank", "i-dedupe", "i-tidy", "i-mail", "i-pdf", "i-tr", "i-off"].includes(t.install));
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);
/** The stand-in host: answers the last request from the recorded real runs. @param {any} s */
const host = (s) => {
  const o = s.outbound.at(-1);
  const id = TOOLS.find((/** @type {any} */ t) => t.install === o.tool).id;
  const r = CH.runs.find((/** @type {any} */ x) => x.tool === id && x.input === o.input);
  return reduce(s, { type: "host", run: o.run, out: r ? { ok: r.output } : { err: "NO_RECORD" } });
};
const win = () => resultWindow({ id: "w1", text: CH.start, temporary: true, tools: TOOLS });

test("three user-pressed steps, no clipboard, each request carries nothing of the parent", () => {
  let s = win();
  for (const t of ["i-blank", "i-dedupe", "i-tidy"]) s = host(run(s, [{ type: "open", mode: "all" }, { type: "pick", install: t }]));
  assert.equal(s.cur, 3);
  assert.equal(s.revs[3], CH.runs[2].output);
  assert.equal(s.copied, 0);
  for (const o of s.outbound) assert.deepEqual([o.grants, o.writeBack, o.temporary], [[], false, true]);
  const html = renderResultWindow(s);
  assert.match(html, /合并空行：第 0 版 → 第 1 版，完成/);
  assert.match(html, /临时任务：本窗内容不保存/);
  s = run(s, [{ type: "undo" }]);
  assert.equal(s.cur, 2);
  assert.equal(s.outbound.length, 3, "undo re-runs nothing");
});

test("the menu is recomputed for the result; non-text, external and disabled tools say why", () => {
  const m = menu(win());
  const by = (/** @type {string} */ k) => /** @type {any} */ (m.find((x) => x.install === k));
  assert.ok(by("i-dedupe").usable);
  assert.match(by("i-mail").reasons.join(), /外部服务/);
  assert.match(by("i-pdf").reasons.join(), /只处理文件/);
  assert.match(by("i-tr").reasons.join(), /缺少依赖|外部服务/);
  assert.match(by("i-off").reasons.join(), /已停用/);
  const s = run(win(), [{ type: "open", mode: "all" }, { type: "pick", install: "i-mail" }]);
  assert.deepEqual(s.outbound, []);
  assert.match(String(s.notice), /不能用/);
});

test("partial: only the selection goes out, a preview first, unselected parts exactly equal", () => {
  let s = win();
  for (const t of ["i-blank", "i-dedupe", "i-tidy"]) s = host(run(s, [{ type: "open", mode: "all" }, { type: "pick", install: t }]));
  const t = s.revs[s.cur];
  assert.equal(run(s, [{ type: "open", mode: "part" }]).notice, "请先选中要处理的文字", "no selection never means the whole text");
  const a = t.indexOf("周会\n"), b = t.indexOf("行动项");
  s = run(s, [{ type: "select", start: a, end: b }, { type: "open", mode: "part" }, { type: "pick", install: "i-dedupe" }]);
  assert.equal(s.outbound.at(-1).input, t.slice(a, b));
  s = host(s);
  assert.equal(s.revs[s.cur], t, "candidate only");
  assert.match(renderResultWindow(s), /应用到本窗/);
  s = run(s, [{ type: "apply", id: s.candidates[0].id }]);
  const now = s.revs[s.cur];
  assert.equal(now.slice(0, a), t.slice(0, a));
  assert.equal(now.slice(now.length - (t.length - b)), t.slice(b));
  assert.equal(now.slice(a, now.length - (t.length - b)), CH.runs[3].output);
});

test("edits, stale offsets, foreign answers, cancel and close", () => {
  let s = run(win(), [{ type: "select", start: 2, end: 6 }, { type: "open", mode: "part" }, { type: "pick", install: "i-dedupe" }, { type: "edit", text: "改过\n" }]);
  s = run(s, [{ type: "host", run: s.outbound.at(-1).run, out: { ok: "片段" } }]);
  assert.match(renderResultWindow(s), /不能用旧选区应用/);
  s = run(s, [{ type: "apply", id: s.candidates[0].id }]);
  assert.equal(s.revs[s.cur], "改过\n");
  assert.equal(run(s, [{ type: "host", run: "w2-step-1", out: { ok: "x" } }]).notice, "这个结果不属于当前结果窗，已忽略");
  let c = run(win(), [{ type: "open", mode: "all" }, { type: "pick", install: "i-blank" }]);
  const r = c.outbound.at(-1).run;
  c = run(c, [{ type: "cancel", run: r }, { type: "host", run: r, out: { ok: "late" } }]);
  assert.equal(c.cur, 0);
  let d = run(win(), [{ type: "open", mode: "all" }, { type: "pick", install: "i-blank" }, { type: "close" }]);
  d = host(Object.assign(d, { outbound: d.outbound }));
  assert.equal(d.closed, true);
  assert.equal(d.revs[0], "", "released");
  assert.match(renderResultWindow(d), /已关闭/);
});

test("selection edges never split a character", () => {
  const t = "a👨‍👩‍👧b\r\nc👍🏽";
  assert.equal(edgeOk(t, 2), false, "inside a surrogate pair");
  assert.equal(edgeOk(t, 3), false, "next to a joiner");
  assert.equal(edgeOk(t, t.indexOf("\n")), false, "between CR and LF");
  assert.equal(edgeOk(t, t.length - 2), false, "before a skin tone");
  assert.equal(edgeOk(t, 1), true);
  const s = run(resultWindow({ id: "w", text: t, tools: TOOLS }), [{ type: "select", start: 0, end: 2 }, { type: "open", mode: "part" }, { type: "pick", install: "i-dedupe" }]);
  assert.deepEqual(s.outbound, []);
  assert.match(String(s.notice), /拆开/);
});
