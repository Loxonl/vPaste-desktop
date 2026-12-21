// @ts-check
/**
 * R02 (E-P17-1 choice A): a call-phase STORE_FAILED means the action's intent could not be
 * written, so nothing was handed over. The task window says 未提交 and that nothing is retried;
 * it never borrows the deliver-phase text ("结果没能保存…") or the uncertain text, and an
 * unknown action keeps reading 状态未知 / 不确定.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { panels, reduce } from "../src/panel.js";
import { renderTaskWindow } from "../src/render-panel.js";

const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);
const launch = { type: /** @type {const} */ ("launch"), runId: "r-s", script: "发信", input: "周报", output: "mailReceipt", interactive: true, mainGen: 1, services: ["mail.demo"] };
/** @param {string} state @param {string} code @param {string} phase */
const ended = (state, code, phase) => run(panels(), [launch, { type: "effect", runId: "r-s", effect: { label: "发送", state } }, { type: "fail", runId: "r-s", code, phase }]);

test("STORE_FAILED in call reads 未提交 and is told apart from 不确定", () => {
  const html = renderTaskWindow(ended("notSubmitted", "STORE_FAILED", "call"), "r-s");
  assert.match(html, /未提交/);
  assert.match(html, /没有交出/);
  assert.match(html, /不会自动重试/);
  assert.doesNotMatch(html, /结果没能保存/);
  assert.doesNotMatch(html, /不确定|状态未知/);
});

test("STORE_FAILED in deliver keeps its own text (the product was not saved)", () => {
  const html = renderTaskWindow(run(panels(), [launch, { type: "fail", runId: "r-s", code: "STORE_FAILED", phase: "deliver" }]), "r-s");
  assert.match(html, /结果没能保存/);
});

test("an action that may have been done reads 状态未知, never 未提交", () => {
  const html = renderTaskWindow(ended("unknown", "EFFECT_UNKNOWN", "call"), "r-s");
  assert.match(html, /状态未知/);
  assert.doesNotMatch(html, /发送未提交|本次没有交出/);
});
