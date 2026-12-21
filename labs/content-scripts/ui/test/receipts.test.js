// @ts-check
/**
 * P7-05: the task window keeps three things apart after a send: the public end (locked at
 * the first terminal decision), the action row, and the text it shows. A late trusted
 * receipt for the same request corrects only an "unknown" row in place: no second row, no
 * new end, no notice, no unread mark. Anything else (a duplicate, a contradiction, another
 * run's or another action's receipt) is dropped and counted.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { panels, reduce } from "../src/panel.js";
import { renderTaskWindow } from "../src/render-panel.js";

const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);
const mail = { type: /** @type {const} */ ("launch"), runId: "r-m", script: "发信", input: "周报", output: "mailReceipt", interactive: true, mainGen: 1, services: ["mail.demo"] };
/** @param {string} state @param {string} code */
const ended = (state, code) => run(panels(), [mail, { type: "effect", runId: "r-m", effect: { label: "发送", state } }, { type: "fail", runId: "r-m", code, phase: "call" }]);

test("the four public shapes: end, row and text stay distinct", () => {
  const rows = [
    ["notSubmitted", "SEND_REJECTED", /发送未提交/, /发送：未提交/],
    ["failed", "SEND_REJECTED", /拒收了已提交的发送/, /发送：失败/],
    ["unknown", "EFFECT_UNKNOWN", /外部动作状态未知/, /发送：状态未知/],
    ["unknown", "CANCELLED", /取消不会撤回已提交的动作/, /发送：状态未知/],
    ["accepted", "CANCELLED", /取消不会撤回已提交的动作/, /发送：已提交/],
  ];
  for (const [state, code, endRe, rowRe] of rows) {
    const html = renderTaskWindow(ended(/** @type {string} */ (state), /** @type {string} */ (code)), "r-m");
    assert.match(html, /** @type {RegExp} */ (endRe), `${state}/${code}`);
    assert.match(html, /** @type {RegExp} */ (rowRe), `${state}/${code}`);
  }
});

test("a late trusted receipt corrects the unknown row in place and nothing else", () => {
  for (const [code, accepted, rowText] of [["EFFECT_UNKNOWN", true, "发送：已提交"], ["CANCELLED", true, "发送：已提交"], ["EFFECT_UNKNOWN", false, "发送：失败"]]) {
    const before = ended("unknown", /** @type {string} */ (code));
    const s = reduce(before, { type: "receipt", runId: "r-m", label: "发送", accepted: /** @type {boolean} */ (accepted) });
    const t = s.tasks["r-m"];
    assert.deepEqual(t.end, before.tasks["r-m"].end, "the end is locked");
    assert.equal(t.effects.length, 1, "corrected in place, not a second row");
    assert.equal(t.status, "stopped");
    assert.deepEqual([s.toasts.length, s.clipboard.length], [before.toasts.length, 0], "no notice, no delivery");
    assert.ok(renderTaskWindow(s, "r-m").includes(/** @type {string} */ (rowText)), `${code}/${accepted}`);
  }
});

test("duplicate, contradicting and foreign receipts are dropped", () => {
  let s = reduce(ended("unknown", "EFFECT_UNKNOWN"), { type: "receipt", runId: "r-m", label: "发送", accepted: true });
  const fixed = structuredClone(s.tasks["r-m"]);
  s = run(s, [
    { type: "receipt", runId: "r-m", label: "发送", accepted: true },
    { type: "receipt", runId: "r-m", label: "发送", accepted: false },
    { type: "receipt", runId: "r-m", label: "另一项", accepted: true },
    { type: "receipt", runId: "r-x", label: "发送", accepted: true },
  ]);
  assert.deepEqual(s.tasks["r-m"], fixed);
  assert.deepEqual(s.dropped.slice(-4), ["receiptNotUnknown", "receiptNotUnknown", "receiptNoRow", "noRun"]);
  // A row that was never handed over can never become sent.
  const never = reduce(ended("notSubmitted", "SEND_REJECTED"), { type: "receipt", runId: "r-m", label: "发送", accepted: true });
  assert.equal(never.tasks["r-m"].effects[0].state, "notSubmitted");
  assert.equal(never.dropped.at(-1), "receiptNotUnknown");
});

test("after cancelling every task at exit, a late receipt still corrects the flagged row", () => {
  let s = run(panels(), [mail, { type: "effect", runId: "r-m", effect: { label: "发送", state: "unknown" } }, { type: "exit" }, { type: "exitChoice", choice: "cancelAll" }]);
  assert.equal(s.tasks["r-m"].effects[0].label, "发送（待核实）");
  s = reduce(s, { type: "receipt", runId: "r-m", label: "发送", accepted: true });
  assert.deepEqual(s.tasks["r-m"].effects, [{ label: "发送", state: "accepted" }], "checked: the flag goes with the unknown state");
  assert.equal(s.tasks["r-m"].end?.code, "CANCELLED");
});
