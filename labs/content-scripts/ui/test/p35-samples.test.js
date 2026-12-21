// @ts-check
/** P35 (研究 04): "我的样例" page over the host's real verdicts (fixtures/samples.json). */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { samplesPage, reduce, summary } from "../src/samples.js";
import { renderSamples } from "../src/render-personal.js";

const FX = JSON.parse(readFileSync(new URL("./fixtures/samples.json", import.meta.url), "utf8"));
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);
const page = () => samplesPage({ script: FX.script, samples: FX.samples });
const results = (/** @type {"buggy"|"fixed"} */ k) => ({ type: "results", results: FX[k].results, hint: FX[k].hint, hintWithSamples: FX[k].hintWithSamples });

test("add, edit, copy, delete; a new sample starts empty, never from a selection", () => {
  let s = run(page(), [{ type: "add" }]);
  assert.deepEqual([s.editing?.input, s.editing?.expected], ["", ""]);
  s = run(s, [{ type: "save" }]);
  assert.equal(s.editing?.error, "请给样例起个名字");
  s = run(s, [{ type: "field", key: "name", value: "保序" }, { type: "save" }]);
  assert.equal(s.editing?.error, "这个脚本已有同名样例");
  s = run(s, [{ type: "field", key: "name", value: "全角" }, { type: "field", key: "input", value: "Ａ\nＡ\n" }, { type: "field", key: "expected", value: "Ａ\n" }, { type: "save" }]);
  assert.equal(s.samples.length, 4);
  s = run(s, [{ type: "copy", id: 4 }, { type: "delete", id: 4 }]);
  assert.deepEqual(s.samples.map((x) => x.name), ["保序", "大小写", "空行", "全角（副本）"]);
  // No event takes text from anywhere but the user's typing.
  assert.equal(run(page(), [{ type: /** @type {any} */ ("fromSelection") }]).samples.length, 3);
});

test("buggy script: one sample fails with a located difference; the revision passes them all", () => {
  let s = run(page(), [results("buggy")]);
  assert.equal(summary(s), "3 个样例：2 个通过，1 个未通过");
  const html = renderSamples(s);
  assert.match(html, /输出不同：第 2 行第 1 列起，结果比预期短/);
  s = run(s, [results("fixed")]);
  assert.equal(summary(s), "3 个样例：3 个通过，0 个未通过");
});

test("an expectation is replaced only with a result the user opened, for that revision", () => {
  let s = run(page(), [results("buggy"), { type: "accept", id: 2 }]);
  assert.equal(s.samples[1].expected, "Apple\napple\nAPPLE\n", "not viewed: unchanged");
  assert.match(String(s.notice), /先查看/);
  s = run(s, [{ type: "view", id: 2 }]);
  assert.match(renderSamples(s), /用这次结果替换预期/);
  assert.match(renderSamples(s), /Apple↵/, "line ends shown");
  // Edited after the run: the old result no longer fits.
  const edited = run(s, [{ type: "edit", id: 2 }, { type: "field", key: "name", value: "大小写 2" }, { type: "save" }, { type: "view", id: 2 }, { type: "accept", id: 2 }]);
  assert.equal(edited.samples[1].expected, "Apple\napple\nAPPLE\n");
  s = run(s, [{ type: "accept", id: 2 }]);
  assert.equal(s.samples[1].expected, "Apple\n");
  assert.equal(s.samples[1].revision, 2);
});

test("repair hint: structure only until the user ticks the invented samples in; copied locally only", () => {
  let s = run(page(), [results("buggy"), { type: "hint" }]);
  assert.ok(!renderSamples(s).includes("APPLE"), "no sample text by default");
  s = run(s, [{ type: "copyHint" }]);
  assert.ok(!s.copied[0].includes("APPLE"));
  s = run(s, [{ type: "include", on: true }, { type: "copyHint" }]);
  assert.ok(s.copied[1].includes("APPLE"));
  assert.match(renderSamples(s), /不会发送给任何 AI 或服务/);
});

test("not testable: the reason, and no way to add samples", () => {
  const s = run(samplesPage({ script: { install: "i-mail", name: "发邮件（模拟）", source: "官方精选" }, samples: [], testable: FX.untestable }), [{ type: "add" }]);
  assert.equal(s.editing, null);
  assert.match(renderSamples(s), /不能用样例测试：脚本需要.*发送邮件/);
});

test("checkpoint A in the offline entry: run, see one failure, switch to the revised script, all pass", async () => {
  const { scenarios } = await import("../preview/personal-scenarios.js");
  const sc = scenarios("five").find((x) => x.id === "samples");
  assert.ok(sc);
  const act = (/** @type {any} */ st, /** @type {string} */ a, /** @type {any} */ arg = null) => sc.reduce(st, { type: "act", act: a, arg });
  let st = act(sc.state, "run");
  assert.match(sc.view(st), /2 个通过，1 个未通过/);
  st = act(act(st, "revise"), "run");
  assert.match(sc.view(st), /3 个通过，0 个未通过/);
  assert.ok(!sc.view(st).includes("改用修订后的脚本"));
});
