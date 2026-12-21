// @ts-check
// P11-01: the connected path selector → grant → run → parameter question → result → task
// centre → library, through the real reducers only, plus the reset. Every assertion reads
// the shell's own trace line (what the user sees) or the machine state behind it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { shell, reduce, view } from "../src/shell.js";

const CAT = JSON.parse(readFileSync(new URL("./fixtures/catalog.json", import.meta.url), "utf8")).signed;
/** @param {any} s @param {any[]} es */
const play = (s, es) => es.reduce(reduce, s);
const k = (/** @type {string} */ key, shift = false) => ({ type: "key", key, shift });
const last = (/** @type {any} */ s) => s.trace[s.trace.length - 1].shows;

test("the whole path: selection → selector → grant → question → result → centre → library", () => {
  let s = shell({ catalog: CAT });
  assert.match(last(s), /^主窗 \| 焦点：历史第 1 张$/);
  s = play(s, [k("F6"), k("Enter")]);
  assert.equal(s.stage, "selector");
  assert.match(last(s), /焦点：搜索框/);
  s = play(s, [{ type: "text", value: "译成" }, k("ArrowDown")]);
  assert.match(last(s), /焦点：译成英文/);
  s = reduce(s, k("Enter"));
  assert.equal(s.stage, "gate");
  assert.match(last(s), /焦点：拒绝/, "the grant page opens on the safe control");
  s = play(s, [k("Tab"), k("Enter")]);
  assert.equal(s.stage, "task");
  assert.match(last(s), /任务 甲：运行中 · 准备译文请求/);
  s = reduce(s, { type: "host" });
  assert.match(last(s), /等待你回答.*焦点：语气（自然）/);
  assert.match(view(s), /<form class="cs-ask"/);
  // Enter in a field moves on, Space toggles, the input method keeps its Enter.
  s = play(s, [k("Enter"), k(" "), k("Tab"), { type: "compose", phase: "start" }, k("Enter"), { type: "compose", phase: "end", text: "【译】" }, k("Enter")]);
  assert.match(last(s), /焦点：提交/);
  const form = s.panels.tasks.r1.ask.form;
  assert.deepEqual(form.values, { tone: "自然", keepLines: false, prefix: "【译】" });
  s = play(s, [k("Enter"), k("Enter")]);
  assert.deepEqual(s.panels.tasks.r1.answers, [{ requestId: "r1-q1", value: { submitted: { tone: "自然", keepLines: false, prefix: "【译】" } } }], "a double Enter answers once");
  s = play(s, [{ type: "host" }, { type: "host" }]);
  assert.match(last(s), /已完成.*结果 3 项/);
  s = reduce(s, k("Escape"));
  assert.equal(s.stage, "main");
  assert.match(last(s), /任务中心 等待 0 · 运行 0 · 完成 1/);
  s = reduce(s, { type: "go", to: "centre" });
  assert.match(view(s), /已完成（1）/);
  s = play(s, [{ type: "go", to: "library" }, k("ArrowRight")]);
  // X-P27-2 (approved change, evidence/p27/before-x-p27-2.txt): the readout uses the tab's own words.
  assert.match(last(s), /脚本管理 \| 焦点：官方精选页签/);
  const again = reduce(s, { type: "reset" });
  assert.deepEqual({ ...again, trace: [] }, { ...shell({ catalog: CAT }), trace: [] }, "reset gives the same scene");
});

test("closing a dialog puts focus back where it was; a refusal starts nothing", () => {
  let s = play(shell(), [k("F6"), k("Enter"), k("Escape")]);
  assert.equal(s.stage, "main");
  assert.match(last(s), /焦点：选区卡片/, "Esc in the selector returns to the selection card");
  s = play(s, [k("Enter"), { type: "text", value: "译成" }, k("ArrowDown"), k("Enter"), k("Escape")]);
  assert.equal(s.stage, "main");
  assert.match(last(s), /未启动“译成英文”/);
  assert.equal(Object.keys(s.panels.tasks).length, 0);
  assert.match(last(s), /焦点：选区卡片/);
});

test("a fast result opens no window and says so once; a high-tier script needs the trust preview", () => {
  let s = play(shell(), [k("F6"), k("Enter"), { type: "text", value: "去掉" }, k("ArrowDown"), k("Enter")]);
  assert.equal(s.stage, "main");
  assert.match(last(s), /提示：已复制处理结果/);
  s = reduce(s, k("Tab"));
  assert.doesNotMatch(last(s), /已复制处理结果/, "the notice does not repeat");
  s = play(s, [k("Enter"), { type: "text", value: "工具" }, k("ArrowDown"), k("Enter")]);
  assert.match(last(s), /宿主确认 \| 焦点：取消/);
  s = play(s, [k("Enter")]);
  assert.equal(Object.keys(s.panels.tasks).length, 1, "only the fast task ran");
});

test("leaving a running task for the library keeps it in the centre and it can be recovered", () => {
  let s = play(shell(), [k("F6"), k("Enter"), { type: "text", value: "对照" }, k("ArrowDown"), k("Enter"), { type: "host" }]);
  assert.match(last(s), /等待你回答/);
  s = reduce(s, { type: "go", to: "library" });
  assert.match(last(s), /任务中心 等待 1/);
  s = reduce(s, { type: "recover", runId: "r1" });
  assert.equal(s.stage, "task");
  assert.match(last(s), /焦点：显示/);
});

test("a manual launch skips restored run ids", () => {
  const tasks = [{ runId: "r1", script: "old", lines: [{ request: null, kind: "task", reading: "仅保存原文", prompt: "已保存", retryOffered: true }] }];
  const restored = reduce(shell({ catalog: CAT }), { type: "restart", tasks });
  const s = play(restored, [k("F6"), k("Enter"), { type: "text", value: "译成" }, k("ArrowDown"), k("Enter"), k("Tab"), k("Enter")]);
  assert.deepEqual(s.panels.tasks.r1, restored.panels.tasks.r1);
  assert.deepEqual(Object.keys(s.runs), ["r2"]);
  assert.equal(s.panels.windows.r2.visible, true);
});
