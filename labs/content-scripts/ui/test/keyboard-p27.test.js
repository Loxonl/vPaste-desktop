// P27-03: keyboard properties over every state the shared sequences reach, not only the
// paths someone wrote down. Deterministic (fixed seed), synthetic, in-process.
import { test } from "node:test";
import assert from "node:assert/strict";
import { SEQUENCES } from "../tools/trace.js";
import { shell, reduce } from "../src/shell.js";

const k = (/** @type {string} */ key, shift = false) => ({ type: "key", key, shift });
const focus = (/** @type {any} */ s) => /焦点：[^|]*/.exec(s.trace.at(-1).shows)?.[0].trim() ?? "";
/** Every state reached by a prefix of a shared sequence. */
function* states() {
  for (const [name, evs] of Object.entries(SEQUENCES)) {
    let s = shell();
    for (let i = 0; i < evs.length; i++) { s = reduce(s, evs[i]); yield { name, i, s }; }
  }
}
/** Small fixed-seed generator so a failure names a replayable walk. */
/** Pages where Enter may start a run: the selector (no grant needed) and the host gate. */
const STARTS = new Set(["selector", "gate"]);
/** Is a text field composing right now (selector search, main, a question's text field)? */
const composing = (/** @type {any} */ s) => !!(s.sel?.composing || s.main?.composing || (s.current && s.panels.tasks[s.current]?.ask?.form?.composing));
const rng = (seed) => () => ((seed = (seed * 1103515245 + 12345) >>> 0) / 2 ** 32);

test("Shift+Tab undoes Tab wherever Tab moves focus within a page", () => {
  const bad = [];
  for (const { name, i, s } of states()) {
    const a = reduce(s, k("Tab"));
    if (a.stage !== s.stage || focus(a) === focus(s)) continue;
    const b = reduce(a, k("Tab", true));
    if (b.stage !== s.stage || focus(b) !== focus(s)) bad.push(`${name}@${i} ${s.stage}: ${focus(s)} → ${focus(a)} → ${focus(b)}`);
  }
  assert.deepEqual(bad, []);
});

test("every state answers every key with a focus line, and nothing starts outside the selector or the gate", () => {
  const keys = ["Tab", "Enter", "Escape", " ", "ArrowDown", "ArrowUp", "Home", "End", "F6"];
  for (const { name, i, s } of states()) {
    for (const key of keys) for (const shift of [false, true]) {
      const n = reduce(s, k(key, shift));
      assert.ok(focus(n) || n.trace.at(-1).shows.includes("焦点"), `${name}@${i} ${key}${shift ? "+Shift" : ""}: no focus line`);
      if (!STARTS.has(s.stage)) assert.equal(Object.keys(n.runs).length, Object.keys(s.runs).length, `${name}@${i} ${key}: a run started outside the selector or the gate`);
    }
  }
});

test("repeated Enter and Esc never start a run twice or leave a dialog half open", () => {
  for (const { name, i, s } of states()) {
    if (composing(s)) continue; // the input method owns Enter and Esc; next test
    let n = s;
    for (let j = 0; j < 4; j++) n = reduce(n, k("Enter"));
    assert.ok(Object.keys(n.runs).length <= Object.keys(s.runs).length + 1, `${name}@${i}: Enter x4 started more than one run`);
    let e = n;
    for (let j = 0; j < 6; j++) e = reduce(e, k("Escape"));
    assert.ok(["main", "task"].includes(e.stage), `${name}@${i}: Esc x6 still on ${e.stage}`);
    assert.equal(e.sel, null, `${name}@${i}: selector still open`);
    assert.equal(e.gate, null, `${name}@${i}: gate still open`);
  }
});

test("while the input method is composing, Enter and Esc belong to it", () => {
  const where = new Set();
  for (const { name, i, s } of states()) {
    const c = reduce(s, { type: "compose", phase: "start" });
    if (!composing(c)) continue; // no text field has focus here, so no composition can start
    where.add(c.stage);
    for (const key of ["Enter", "Escape"]) {
      const n = reduce(c, k(key));
      assert.equal(n.stage, c.stage, `${name}@${i} ${key} during composition changed the page`);
      assert.equal(Object.keys(n.runs).length, Object.keys(c.runs).length, `${name}@${i} ${key} during composition started a run`);
    }
  }
  assert.deepEqual([...where].sort(), ["main", "selector", "task"], "the main window, the selector search and a question's text field were all tried");
});

test("random keyboard walks keep the invariants (seed 2718, 40 walks x 60 keys)", () => {
  const r = rng(2718);
  const keys = ["Tab", "Enter", "Escape", " ", "ArrowDown", "ArrowUp", "Home", "End", "F6"];
  for (let w = 0; w < 40; w++) {
    let s = shell(); const path = [];
    for (let j = 0; j < 60; j++) {
      const roll = r();
      const e = roll < 0.05 ? { type: "text", value: "对照" } : roll < 0.1 ? { type: "host" } : k(keys[Math.floor(r() * keys.length)], r() < 0.2);
      path.push(e.type === "key" ? `${e.shift ? "⇧" : ""}${e.key}` : e.type);
      const before = Object.keys(s.runs).length, stage = s.stage;
      s = reduce(s, e);
      assert.ok(focus(s), `walk ${w}: ${path.join(" ")}: no focus line`);
      if (!STARTS.has(stage)) assert.equal(Object.keys(s.runs).length, before, `walk ${w}: ${path.join(" ")}: run outside the selector or the gate`);
      assert.equal(s.panels.autoWrites, 0, `walk ${w}: ${path.join(" ")}: wrote the clipboard by itself`);
    }
  }
});
