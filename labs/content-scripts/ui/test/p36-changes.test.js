// @ts-check
/** P36 (研究 A05): the changes view over the host's diffs (fixtures/diffs.json). */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { changes, reduce, unavailable, spoken, stops } from "../src/changes.js";
import { renderChanges } from "../src/render-personal.js";

const D = JSON.parse(readFileSync(new URL("./fixtures/diffs.json", import.meta.url), "utf8"));
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);
const HELD = { runId: "r1", rev: 1, input: true, output: true };
const shown = (/** @type {string} */ k) => run(changes(), [{ type: "open", held: HELD }, { type: "host", token: { runId: "r1", rev: 1 }, data: D[k] }]);

test("only texts the task still holds; otherwise the reason, and no read is requested", () => {
  for (const [h, why] of [[{ ...HELD, closed: true }, /任务已关闭/], [{ ...HELD, released: true, temporary: true }, /临时任务/], [{ ...HELD, input: false }, /没有保留原文/], [{ ...HELD, output: false }, /还没有结果/]]) {
    const s = run(changes(), [{ type: "open", held: h }]);
    assert.equal(s.status, "unavailable");
    assert.match(String(s.why), /** @type {RegExp} */ (why));
    assert.deepEqual(s.outbound, [], "nothing asked of the host");
    assert.match(renderChanges(s), /无法比较/);
  }
  assert.equal(unavailable(HELD), null);
});

test("each named case renders with text labels, visible whitespace and line ends", () => {
  assert.match(renderChanges(shown("same")), /两边相同，共 2 行/);
  assert.match(renderChanges(shown("emptyOut")), /删除 1 行/);
  const eol = renderChanges(shown("eol"));
  assert.match(eol, /修改（只差换行符）/);
  assert.match(eol, /␍↵/);
  assert.match(renderChanges(shown("emoji")), /\[删:👍\]/);
  assert.match(renderChanges(shown("indent")), /\[增:····\]/);
  assert.match(renderChanges(shown("tail")), /删除 1 行，相同 2 行/);
  assert.match(renderChanges(shown("mixed")), /修改 1 行/);
  const long = renderChanges(shown("long"));
  assert.match(long, /省略 17 行相同内容/);
  assert.doesNotMatch(renderChanges({ ...shown("indent"), marks: false }), /····/);
  // Plain text only.
  assert.doesNotMatch(renderChanges(shown("tidy")), /<script|<b>/);
});

test("over budget: a summary that says so, never 'same', nothing to copy", () => {
  const html = renderChanges(shown("summary"));
  assert.match(html, /未逐行比较/);
  assert.match(html, /不代表中间部分相同/);
  assert.doesNotMatch(html, /两边相同|data-act="[^"]*[cC]opy/);
});

test("late, foreign or post-close answers are dropped; a new result makes the view stale", () => {
  let s = run(changes(), [{ type: "open", held: HELD }, { type: "host", token: { runId: "r1", rev: 2 }, data: D.tidy }]);
  assert.equal(s.status, "waiting"); assert.equal(s.dropped, 1);
  s = run(s, [{ type: "resultChanged", rev: 2 }, { type: "host", token: { runId: "r1", rev: 1 }, data: D.tidy }]);
  assert.equal(s.status, "stale"); assert.equal(s.data, null); assert.equal(s.dropped, 2);
  s = run(changes(), [{ type: "open", held: HELD }, { type: "close" }, { type: "host", token: { runId: "r1", rev: 1 }, data: D.tidy }]);
  assert.equal(s.status, "closed"); assert.equal(s.data, null); assert.equal(renderChanges(s), "");
  s = run(changes(), [{ type: "open", held: HELD }, { type: "cancel" }]);
  assert.deepEqual(s.outbound.map((/** @type {any} */ o) => Object.keys(o)[0]), ["compute", "cancel"]);
  assert.match(renderChanges(s), /已取消/);
});

test("keyboard jumps between changes, wraps, and one column for narrow windows", () => {
  let s = shown("tidy");
  const st = stops(s.data);
  s = run(s, [{ type: "key", key: "F7" }]); assert.equal(s.at, st[0]);
  s = run(s, [{ type: "key", key: "n" }]); assert.equal(s.at, st[1]);
  s = run(s, [{ type: "key", key: "F7", shift: true }, { type: "key", key: "p" }]); assert.equal(s.at, st[st.length - 1]);
  assert.match(renderChanges(s), /aria-current="true"/);
  const narrow = renderChanges(s, { narrow: true });
  assert.match(narrow, /改为/); assert.doesNotMatch(narrow, /<thead>/);
  assert.equal(spoken(D.tidy), "修改 3 行，新增 0 行，删除 1 行，相同 1 行");
});

test("the same component shows a personal sample (expected vs this result)", () => {
  const html = renderChanges(shown("sample"), { a: "预期", b: "这次结果" });
  assert.match(html, /查看变化：预期 → 这次结果/);
  assert.match(html, /删除 2 行，相同 1 行/);
});
