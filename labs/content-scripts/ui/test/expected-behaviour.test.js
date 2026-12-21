// @ts-check
// P11-06: one expectation for three views. The shared file must be what the state machine
// produces today, every sequence must start from the same reset scene, replays must agree,
// and every platform check must be exercised by at least one step.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { build, CHECKS, PURPOSE } from "../tools/expect.js";
import { SEQUENCES } from "../tools/trace.js";

const file = new URL("fixtures/expected-behaviour.json", import.meta.url);

test("the shared expectation is exactly what the state machine produces (regenerate with node tools/expect.js)", () => {
  assert.deepEqual(JSON.parse(readFileSync(file, "utf8")), JSON.parse(JSON.stringify(build())));
});

test("same initial state for every sequence, and the same result on every replay", () => {
  const b = build();
  for (const s of b.sequences) assert.equal(s.steps[0].sees, b.initial, s.name);
  assert.deepEqual(build(), b);
  assert.deepEqual(Object.keys(PURPOSE).sort(), Object.keys(SEQUENCES).sort(), "every sequence says what it is for");
});

test("each step runs from a user action to a final display, and every platform check is exercised", () => {
  const b = build();
  for (const s of b.sequences) for (const x of s.steps) { assert.ok(x.action && x.sees, `${s.name} ${x.n}`); }
  for (const k of Object.keys(CHECKS)) assert.ok(b.pending[k].steps > 0, `${k} is touched by no step`);
  for (const v of Object.values(b.pending)) for (const side of ["webview", "winui", "macos"]) assert.ok(/** @type {any} */ (v)[side], side);
});

test("a few anchors a native view can check by eye", () => {
  const seq = Object.fromEntries(build().sequences.map((s) => [s.name, s.steps]));
  assert.match(seq["refuse-grant"].at(-1).sees, /主窗 \| 焦点：选区卡片 \| 提示：未启动“译成英文”：你没有同意/);
  assert.match(seq["centre-keyboard"].at(-3).sees, /任务窗 \| 任务 甲：等待你回答/);
  assert.match(seq["delivery-failed"].at(-1).sees, /任务中心/);
  assert.ok(seq["keyboard-translate"].some((x) => x.checks.includes("ime")));
});
