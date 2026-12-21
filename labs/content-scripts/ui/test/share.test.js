// @ts-check
// P12-05: an event copies only what it can change. Every result the panel holds is frozen and
// shared between the state before and after an event, so a tick no longer copies every held
// result (P12-03 measured the per-event copy growing with the results held). The state given
// to reduce is never changed, whatever the event.
import { test } from "node:test";
import assert from "node:assert/strict";
import { panels, reduce } from "../src/panel.js";

/** @param {any} o */
function deepFreeze(o) { if (o && typeof o === "object" && !Object.isFrozen(o)) { Object.freeze(o); for (const v of Object.values(o)) deepFreeze(v); } return o; }

const big = (/** @type {string} */ k) => [{ label: "结果", text: k.padEnd(64 * 1024, "文") }];

test("a tick shares every held result instead of copying it", () => {
  let s = panels();
  for (const r of ["r1", "r2"]) {
    s = reduce(s, { type: "launch", runId: r, script: "合成", input: "输入", output: "panel", mainGen: 0 });
    s = reduce(s, { type: "finish", runId: r, items: big(r) });
  }
  const n = reduce(s, { type: "tick", at: s.now + 1 });
  assert.equal(n.tasks.r1.result, s.tasks.r1.result);
  assert.equal(n.tasks.r2.result, s.tasks.r2.result);
  assert.notEqual(n.tasks.r1, s.tasks.r1, "the task itself is still a new object");
});

test("held results and copy requests cannot be changed through the state", () => {
  let s = panels();
  const items = big("r");
  s = reduce(s, { type: "launch", runId: "r", script: "合成", input: "输入", output: "panel", mainGen: 0 });
  s = reduce(s, { type: "finish", runId: "r", items });
  items[0].text = "调用方后来改了自己的数组";
  assert.ok(s.tasks.r.result?.items[0].text.startsWith("r"), "the result is the panel's own copy");
  assert.ok(Object.isFrozen(s.tasks.r.result) && Object.isFrozen(s.tasks.r.result?.items) && Object.isFrozen(s.tasks.r.result?.items[0]));
  s = reduce(s, { type: "recover", runId: "r" });
  s = reduce(s, { type: "copyItem", runId: "r", generation: s.windows.r.generation, index: 0 });
  assert.ok(Object.isFrozen(s.clipboard[0]));
});

test("reduce never changes the state it was given, for every kind of event", () => {
  /** @type {any[]} */
  const events = [
    { type: "launch", runId: "a", script: "甲", input: "原文", output: "panel", interactive: true, total: 3, mainGen: 0 },
    { type: "launch", runId: "b", script: "乙", input: "原文", output: "clipboard", mainGen: 0 },
    { type: "progress", runId: "a", step: "第一步", done: 1 },
    { type: "ask", runId: "a", requestId: "q1", kind: "question", title: "确认？" },
    { type: "recover", runId: "a" },
    { type: "pin", runId: "a", on: true }, { type: "onTop", runId: "a", on: true },
    { type: "focus", to: { kind: "main" } }, { type: "openMain" },
    { type: "ready", runId: "a", generation: 1 },
    { type: "answer", runId: "a", generation: 1, requestId: "q1", revision: 0, value: "好" },
    { type: "effect", runId: "a", effect: { label: "发送", state: "accepted" } },
    { type: "tick", at: 10 }, { type: "hide", runId: "a" }, { type: "rebuild", runId: "a" },
    { type: "finish", runId: "a", items: big("a") }, { type: "fail", runId: "b", code: "TIMEOUT", phase: "run" },
    { type: "recover", runId: "a" }, { type: "copyItem", runId: "a", generation: 2, index: 0 },
    { type: "close", runId: "a", generation: 2, how: "keyboard" },
    { type: "launch", runId: "c", script: "丙", input: "原文", output: "panel", mainGen: 0 }, { type: "cancel", runId: "c" },
    { type: "release", runId: "a" }, { type: "exit" }, { type: "exitChoice", choice: "back" },
  ];
  let s = panels();
  const seen = new Set();
  for (const e of events) {
    const before = JSON.stringify(s);
    deepFreeze(s);
    const n = reduce(s, e);
    assert.equal(JSON.stringify(s), before, `${e.type} changed the state it was given`);
    seen.add(e.type);
    s = n;
  }
  assert.ok(seen.size >= 20);
});
