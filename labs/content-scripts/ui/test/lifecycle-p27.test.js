// P27-02: the P18 failure and recovery paths, played through the connected shell with the
// same events the native views will get (tools/trace.js SEQUENCES).
import { test } from "node:test";
import assert from "node:assert/strict";
import { SEQUENCES, play, READINGS } from "../tools/trace.js";
import { centre } from "../src/panel.js";
import { shell, reduce } from "../src/shell.js";

const last = (/** @type {string} */ n) => play(SEQUENCES[n]).at(-1);
const run = (/** @type {any[]} */ evs) => evs.reduce(reduce, shell());

test("a receipt that came while the end row could not be written stays a success with a note", () => {
  const t = last("record-unsaved");
  assert.match(t.shows, /说明：通知已受理。记录未保存/);
  assert.match(t.shows, /通知 1：已提交/);
  assert.doesNotMatch(t.shows, /失败|重试一次/);
  const s = run(SEQUENCES["record-unsaved"]);
  const rows = centre(s.panels).finished;
  assert.equal(rows.length, 1);
  assert.deepEqual(rows[0].actions.includes("rerun"), false, "a delivered notice is never offered again");
});

test("after a restart only durable readings come back, and a re-run says where it starts", () => {
  const trace = play(SEQUENCES["restart-readings"]);
  assert.equal(trace[1].stage, "main", "no window opens by itself");
  assert.match(trace[1].shows, /完成 3/, `${READINGS.length} readings, the temporary one is not restored`);
  const s = run(SEQUENCES["restart-readings"].slice(0, 2));
  const rows = Object.fromEntries(centre(s.panels).finished.map((r) => [r.script, r.actions]));
  assert.deepEqual(rows["去掉首尾空白"], ["view", "rerun"]);
  assert.deepEqual(rows["对照大小写"], ["view"], "an interrupted run is not offered as safe to repeat");
  assert.match(trace[5].shows, /请先核实，不会自动重试/);
  // X-P27-1: the key press must not look like it did nothing.
  assert.match(trace.at(-1).shows, /提示：要重新运行“去掉首尾空白”，请在主窗选中内容后再启动；原任务记录不变/);
  assert.equal(Object.keys(run(SEQUENCES["restart-readings"]).runs).length, 0, "nothing was started for the user");
});

test("leaving with a hand-over still unanswered marks it for checking, never as failed or not sent", () => {
  const trace = play(SEQUENCES["exit-unknown"]);
  const at = (/** @type {string} */ ev) => trace.findIndex((x) => x.event === ev);
  const ask = at("退出应用");
  assert.match(trace[ask].shows, /退出确认：运行 1/);
  assert.match(trace[ask + 1].shows, /运行 1/, "waiting changes nothing");
  const end = trace.at(-1).shows;
  assert.match(end, /提交 1（待核实）：状态未知/);
  assert.doesNotMatch(end, /未提交|提交 1：失败/);
});

test("the three surfaces get one input, with what may differ and what to record for every check", async () => {
  const { build, CHECKS, ALLOWED } = await import("../tools/expect.js");
  const b = build();
  assert.match(b.differences, /逐字一致/);
  for (const k of Object.keys(CHECKS)) {
    const p = b.pending[k];
    assert.ok(p.allowed && p.observe, `${k}: allowed and observe`);
    assert.ok(ALLOWED[k], k);
  }
  for (const n of ["record-unsaved", "restart-readings", "exit-unknown"]) assert.ok(b.sequences.some((s) => s.name === n && s.purpose), n);
});
