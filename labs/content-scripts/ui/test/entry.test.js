// @ts-check
import { test } from "node:test";
import assert from "node:assert/strict";
import { candidate, summary, mainWindow, reduce, MENU_ITEMS } from "../src/entry.js";
import { renderEntry, renderMain } from "../src/render-entry.js";

const cards = () => [{ id: "a", label: "第一张" }, { id: "b", label: "第二张\n第二行" }, { id: "c", label: "第三张" }];
/** @param {import("../src/entry.js").MainState} s @param {import("../src/entry.js").MainEvent[]} es */
const run = (s, es) => es.reduce(reduce, s);
const k = (key, shift = false) => ({ type: /** @type {"key"} */ ("key"), key, shift });
const text24 = { show: /** @type {"selection"} */ ("selection"), kind: /** @type {"text"} */ ("text"), count: 24 };

test("P2: only a user-invoked, safe, reliably read selection or a valid screenshot shows", () => {
  const ok = { userInvoked: true, source: /** @type {const} */ ("safe"), read: { status: /** @type {const} */ ("valid"), kind: /** @type {const} */ ("text"), count: 24 } };
  assert.deepEqual(candidate(ok), text24);
  assert.equal(candidate({ ...ok, userInvoked: false }).show, "none");
  for (const src of /** @type {const} */ (["password", "protected", "unknown"])) assert.equal(candidate({ ...ok, source: src }).show, "none", src);
  // Paused or excluded: a hint only, even if a read would have succeeded.
  assert.deepEqual(candidate({ ...ok, paused: true }), { show: "tempOnly" });
  assert.deepEqual(candidate({ ...ok, excluded: true }), { show: "tempOnly" });
  const shot = { sameEpoch: true, fresh: true, attributable: true };
  const empty = { ...ok, read: { status: /** @type {const} */ ("empty") } };
  assert.deepEqual(candidate({ ...empty, screenshot: shot }), { show: "screenshot", kind: "image", count: 1 });
  for (const miss of ["sameEpoch", "fresh", "attributable"]) assert.equal(candidate({ ...empty, screenshot: { ...shot, [miss]: false } }).show, "none", miss);
  // Drift, unknown or expired are never taken as empty, so no screenshot fills in.
  for (const st of /** @type {const} */ (["drift", "unknown", "expired"])) assert.equal(candidate({ ...ok, read: { status: st }, screenshot: shot }).show, "none", st);
  assert.equal(candidate({ ...ok, read: { status: "valid", kind: "text", count: 0 } }).show, "none");
});

test("the entry shows kind and count only, and nothing at all without a candidate", () => {
  const s = mainWindow([{ id: "a", label: "机密正文 ABC" }]);
  assert.equal(renderEntry(s), "", "no empty card, no hit area");
  const t = reduce(s, { type: "candidate", c: text24 });
  const html = renderEntry(t);
  assert.match(html, /aria-label="选区卡片：已选中文本 · 24 字"/);
  assert.ok(!html.includes("机密正文"));
  assert.equal(summary({ show: "selection", kind: "files", count: 3 }), "已选中文件 · 3 项");
  assert.equal(summary({ show: "screenshot", kind: "image", count: 1 }), "刚刚截图");
  assert.ok(renderEntry(reduce(s, { type: "candidate", c: { show: "tempOnly" } })).includes("仅本次使用"));
});

test("P5: two cards, Tab then Enter pastes the second once; the summary never takes focus", () => {
  let s = mainWindow(cards());
  s = run(s, [k("Tab"), { type: "candidate", c: text24 }, k("Enter")]);
  assert.deepEqual(s.pasted, ["b"]);
  assert.deepEqual(s.focus, { region: "history", index: 1 });
  s = run(s, [k("Tab", true), k("Enter")]);
  assert.deepEqual(s.pasted, ["b", "a"]);
  // Quick select off: the backend keeps its own keys; a late summary changes nothing.
  let q = mainWindow(cards(), { quickSelect: false });
  q = run(q, [k("Tab"), { type: "candidate", c: text24 }, { type: "candidateGone" }, k("Enter")]);
  assert.deepEqual(q.passthrough, ["Tab", "Enter"]);
  assert.deepEqual(q.focus, { region: "history", index: 0 });
});

test("F6 reaches the entry; Enter opens the selector once; Esc returns to the card", () => {
  let s = run(mainWindow(cards()), [k("Tab"), k("F6")]);
  assert.deepEqual(s.focus, { region: "history", index: 1 }, "no candidate: F6 does nothing");
  s = run(s, [{ type: "candidate", c: text24 }, k("F6")]);
  assert.deepEqual(s.focus, { region: "entry", back: 1 });
  s = run(s, [k("Enter"), k(" ")]);
  assert.equal(s.selector?.opens, 1);
  assert.deepEqual(s.pasted, [], "Enter on the entry never pastes");
  s = run(s, [{ type: "closeSelector" }, k("Escape")]);
  assert.deepEqual(s.focus, { region: "history", index: 1 });
  // Existing bindings and open popups keep F6.
  assert.deepEqual(run(mainWindow(cards(), { f6Bound: true, candidate: text24 }), [k("F6")]).passthrough, ["F6"]);
  assert.deepEqual(run(mainWindow(cards(), { popup: "dialog", candidate: text24 }), [k("F6")]).passthrough, ["F6"]);
  // The menu action "聚焦选区卡片" is unavailable without a candidate.
  assert.deepEqual(run(mainWindow(cards()), [{ type: "focusEntryAction" }]).focus, { region: "history", index: 0 });
  assert.equal(run(mainWindow(cards(), { candidate: text24 }), [{ type: "focusEntryAction" }]).focus.region, "entry");
});

test("an entry that disappears while focused clears focus and swallows the key", () => {
  let s = run(mainWindow(cards(), { candidate: text24 }), [k("F6"), { type: "candidateGone" }, k("Enter")]);
  assert.deepEqual(s.focus, { region: "none" });
  assert.deepEqual([s.pasted, s.passthrough, s.selector], [[], [], null]);
  // Clicking a stale entry asks to reselect and opens nothing.
  s = run(mainWindow(cards(), { candidate: text24 }), [{ type: "clickEntry", stillValid: false }]);
  assert.equal(s.selector, null);
  assert.match(s.notice, /重新选择/);
});

test("the input method keeps Esc and Enter while composing in search", () => {
  let s = run(mainWindow(cards(), { candidate: text24 }), [{ type: "focusSearch" }, { type: "compositionStart" }, k("Enter"), k("Escape"), { type: "compositionEnd" }]);
  assert.equal(s.searchEnters, 0);
  s = reduce(s, k("Enter"));
  assert.equal(s.searchEnters, 1);
  assert.deepEqual([s.pasted, s.selector], [[], null]);
});

test("a right-click binds the clicked card by identity, whatever the list does next", () => {
  let s = run(mainWindow(cards()), [{ type: "contextMenu", cardId: "b" }]);
  assert.deepEqual(MENU_ITEMS.slice(0, 4), ["copy", "pastePlain", "tags", "delete"], "original items kept");
  s = run(s, [{ type: "refresh", cards: [{ id: "n", label: "新复制" }, { id: "c", label: "第三张" }, { id: "b", label: "第二张\n第二行" }, { id: "a", label: "第一张" }] },
    { type: "candidate", c: text24 }]);
  assert.equal(s.selector, null, "opening a menu, refreshing or a summary starts nothing");
  s = reduce(s, { type: "menuSelect", item: "runScript" });
  assert.deepEqual(s.selector, { origin: "history", cardId: "b", opens: 1 });
  // A failed restore stops and asks to reselect.
  const f = run(mainWindow(cards()), [{ type: "contextMenu", cardId: "c" }, { type: "menuSelect", item: "runScript", stillValid: false }]);
  assert.equal(f.selector, null);
});

test("a multi-line card stays the focused card across a refresh", () => {
  let s = run(mainWindow(cards()), [k("Tab")]);
  s = reduce(s, { type: "refresh", cards: [{ id: "x", label: "最新" }, ...cards()] });
  assert.deepEqual(s.focus, { region: "history", index: 2 });
  s = reduce(s, k("Enter"));
  assert.deepEqual(s.pasted, ["b"]);
  const html = renderMain(s);
  assert.match(html, /id="card-b" aria-selected="true"/);
});
