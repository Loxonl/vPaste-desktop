// @ts-check
// P11-02: the keyboard-only path, step by step: first focus, arrows, the safe control in a
// host confirmation, Enter that moves instead of submitting, the input method owning Enter
// and Esc, a double Enter that answers once, Esc that closes layer by layer, and focus back
// on the selection card after every dialog. Real input methods on Windows and macOS are
// listed as pending checks in the evidence (ev/p11-02/README.md); this is the state machine.
import { test } from "node:test";
import assert from "node:assert/strict";
import { play, SEQUENCES } from "../tools/trace.js";
import { shell, reduce, shows, view } from "../src/shell.js";
const k = (/** @type {string} */ key, shift = false) => /** @type {any} */ ({ type: "key", key, shift });

const seen = (/** @type {string} */ name) => play(SEQUENCES[name]).map((t) => `${t.event} → ${t.shows.replace(/ \| 任务中心.*$/, "")}`);

test("keyboard only: selection → translate → question → result → back to the card", () => {
  assert.deepEqual(seen("keyboard-translate"), [
    "重置 → 主窗 | 焦点：历史第 1 张",
    "按键 F6 → 主窗 | 焦点：选区卡片",
    "按键 Enter → 选择脚本 | 焦点：搜索框",
    "按键 ArrowDown → 选择脚本 | 焦点：去掉首尾空白",
    "按键 ArrowDown → 选择脚本 | 焦点：对照大小写",
    "按键 ArrowDown → 选择脚本 | 焦点：译成英文",
    "按键 Enter → 宿主确认 | 焦点：拒绝",
    "按键 Tab → 宿主确认 | 焦点：仅本次",
    "按键 Enter → 任务窗 | 任务 甲：运行中 · 准备译文请求 | 焦点：当前步骤",
    "宿主执行下一步（模拟） → 任务窗 | 任务 甲：等待你回答 · 准备译文请求 | 焦点：语气（自然）",
    "按键 ArrowDown → 任务窗 | 任务 甲：等待你回答 · 准备译文请求 | 焦点：语气（正式）",
    "按键 Enter → 任务窗 | 任务 甲：等待你回答 · 准备译文请求 | 焦点：保留换行（开）",
    "按键 空格 → 任务窗 | 任务 甲：等待你回答 · 准备译文请求 | 焦点：保留换行（关）",
    "按键 Tab → 任务窗 | 任务 甲：等待你回答 · 准备译文请求 | 焦点：前缀（空）",
    "输入法开始组字 → 任务窗 | 任务 甲：等待你回答 · 准备译文请求 | 焦点：前缀（空）",
    "按键 Enter → 任务窗 | 任务 甲：等待你回答 · 准备译文请求 | 焦点：前缀（空）",
    "按键 Escape → 任务窗 | 任务 甲：等待你回答 · 准备译文请求 | 焦点：前缀（空）",
    "输入法上屏“【译】” → 任务窗 | 任务 甲：等待你回答 · 准备译文请求 | 焦点：前缀（【译】）",
    "按键 Enter → 任务窗 | 任务 甲：等待你回答 · 准备译文请求 | 焦点：提交",
    "按键 Enter → 任务窗 | 任务 甲：运行中 · 准备译文请求 | 焦点：当前步骤",
    "按键 Enter → 任务窗 | 任务 甲：运行中 · 准备译文请求 | 焦点：当前步骤",
    "宿主执行下一步（模拟） → 任务窗 | 任务 甲：运行中 · 调用 translate.demo（模拟服务） | 焦点：当前步骤",
    "宿主执行下一步（模拟） → 任务窗 | 任务 甲：已完成 · 已完成 | 焦点：完成 | 结果 3 项",
    "按键 Escape → 主窗 | 焦点：选区卡片",
  ]);
});

test("Esc closes one layer at a time and focus returns to where the dialog was opened", () => {
  assert.deepEqual(seen("selector-escape-layers").slice(3), [
    "按键 ArrowDown → 选择脚本 | 焦点：去掉首尾空白",
    "按键 ArrowRight → 选择脚本 | 焦点：去掉首尾空白",
    "按键 Escape → 选择脚本 | 焦点：去掉首尾空白",
    "按键 Escape → 主窗 | 焦点：选区卡片",
    "按键 Escape → 主窗 | 焦点：历史第 1 张",
  ]);
  for (const name of ["refuse-grant", "trust-cancel"]) assert.match(seen(name).at(-1) ?? "", /主窗 \| 焦点：选区卡片 \| 提示：未启动/, name);
});

test("the input method keeps Enter and Esc in the selector search too", () => {
  const s = seen("selector-ime");
  assert.deepEqual(s.slice(3, 7).map((x) => x.split(" → ")[1]), Array(4).fill("选择脚本 | 焦点：搜索框"));
  assert.match(s[7], /焦点：对照大小写/, "the committed text filters the list");
});

test("task centre by keyboard: first focus, arrows between rows, Tab between buttons, Enter acts, Esc back", () => {
  let s = shell();
  for (const e of [k("F6"), k("Enter"), { type: "text", value: "对照" }, k("ArrowDown"), k("Enter"), { type: "host" }, { type: "go", to: "centre" }]) s = reduce(s, /** @type {any} */ (e));
  assert.equal(s.stage, "centre");
  assert.match(shows(s), /焦点：找回任务 甲/);
  assert.match(view(s), /<button[^>]*aria-label="找回任务 甲"[^>]*data-focused="true"/);
  s = reduce(s, k("Tab"));
  assert.match(shows(s), /焦点：取消任务 甲/);
  s = reduce(s, k("Tab"));
  assert.match(shows(s), /焦点：找回任务 甲/, "Tab wraps inside the centre");
  s = reduce(s, k("Enter"));
  assert.equal(s.stage, "task");
  assert.match(shows(s), /任务 甲：等待你回答/);
  s = reduce(s, { type: "go", to: "centre" });
  s = reduce(s, k("Escape"));
  assert.equal(s.stage, "main");
});

test("an empty task centre still takes focus and says so", () => {
  const s = reduce(shell(), { type: "go", to: "centre" });
  assert.match(shows(s), /焦点：没有任务/);
  assert.match(view(s), /class="cs-centre"[^>]*tabindex="-1"[^>]*data-focused="true"|data-focused="true"[^>]*class="cs-centre"/);
});
