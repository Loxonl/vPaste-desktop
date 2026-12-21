// @ts-check
/**
 * P49: STORE_FAILED in the call phase reads the same whether it travelled in a wire 1.1 finish
 * or was kept on the host (wire 1, choice A). When an earlier action of the run was handed over
 * and confirmed, the window keeps each action's result and never calls the whole run 未提交.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { panels, reduce } from "../src/panel.js";
import { renderTaskWindow } from "../src/render-panel.js";

const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);
const launch = { type: /** @type {const} */ ("launch"), runId: "r-2", script: "翻译后发送", input: "周报", output: "mailReceipt", interactive: true, mainGen: 1, services: ["translate.demo", "mail.demo"] };

test("first action confirmed, second not submitted: each keeps its own result", () => {
  const html = renderTaskWindow(run(panels(), [launch,
    { type: "effect", runId: "r-2", effect: { label: "翻译", state: "accepted" } },
    { type: "effect", runId: "r-2", effect: { label: "发送", state: "notSubmitted" } },
    { type: "fail", runId: "r-2", code: "STORE_FAILED", phase: "call" }]), "r-2");
  assert.match(html, /部分完成：1 项已提交，1 项没有完成/);
  assert.match(html, /不会撤回，也不会自动重试/);
  assert.doesNotMatch(html, /本次没有交出任何动作/);
  assert.match(html, /翻译/);
  assert.match(html, /发送/);
});

test("only one action and it was not handed over: 未提交, as in R02", () => {
  const html = renderTaskWindow(run(panels(), [launch,
    { type: "effect", runId: "r-2", effect: { label: "发送", state: "notSubmitted" } },
    { type: "fail", runId: "r-2", code: "STORE_FAILED", phase: "call" }]), "r-2");
  assert.match(html, /未提交：本机记录没能写入/);
});
