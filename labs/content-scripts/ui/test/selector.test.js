// @ts-check
import { test } from "node:test";
import assert from "node:assert/strict";
import { selector, reduce, rows, title, emptyActions, checks } from "../src/selector.js";
import { renderSelector } from "../src/render-entry.js";
import { catalog } from "./fixtures.js";

const textIn = { summary: "已选中文本 · 24 字", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };
/** @param {import("../src/selector.js").SelState} s @param {import("../src/selector.js").SelEvent[]} es */
const run = (s, es) => es.reduce(reduce, s);
const k = (key, extra = {}) => ({ type: /** @type {"key"} */ ("key"), key, ...extra });
const ids = (/** @type {import("../src/selector.js").Row[]} */ r) => r.map((x) => x.script.id);

test("usable scripts first; others only under the reasons, never launchable", () => {
  const s = selector(textIn, "macos", catalog());
  assert.equal(title(s), "选择脚本 · 已选中文本 · 24 字");
  const r = rows(s);
  assert.deepEqual(ids(r.usable), ["local.trim", "local.compare", "example.translate"]);
  assert.deepEqual(ids(r.unavailable), ["example.mail", "me.toolcheck"], "image and files scripts are not listed for text");
  assert.deepEqual(r.unavailable.map((x) => x.reasons), [["尚未配置"], ["仅支持另一平台"]]);
  // Even when shown and focused, an unavailable row does nothing on Enter.
  const t = run(s, [{ type: "toggleUnavailable" }, { type: "focusRow", id: "example.mail" }, k("Enter")]);
  assert.deepEqual(t.launched, []);
  const html = renderSelector(t);
  assert.match(html, /id="row-example.mail" aria-selected="true" aria-disabled="true"/);
  assert.match(html, /查看不可用原因（2）/);
});

test("search is local; an empty list offers clear, library and create, and sends nothing", () => {
  let s = run(selector(textIn, "windows", catalog()), [{ type: "type", query: "翻译" }]);
  assert.deepEqual(ids(rows(s).usable), ["example.translate"]);
  s = run(s, [{ type: "type", query: "files" }]);
  assert.deepEqual(ids(rows(s).usable), [], "types match only within this input's kind");
  s = run(s, [{ type: "type", query: "不存在的脚本" }]);
  assert.deepEqual(emptyActions(s), ["clearSearch", "goLibrary", "create"]);
  s = run(s, [{ type: "action", name: "goLibrary" }, { type: "action", name: "create" }]);
  assert.deepEqual(s.outbound, [{ to: "goLibrary" }, { to: "create" }], "no query, input or names leave");
  s = run(s, [{ type: "action", name: "clearSearch" }]);
  assert.equal(rows(s).usable.length, 4);
  const files = selector({ summary: "已选中文件 · 3 项", kind: "files", origin: "selection" }, "windows", catalog());
  assert.deepEqual(emptyActions(files), ["goLibrary", "create"], "PDF script listed only with its missing converter");
  assert.deepEqual(rows(files).unavailable[0].reasons, ["缺少依赖：PDF 转换器"]);
});

test("every change raises the revision; Enter needs a row focused in the latest one", () => {
  let s = run(selector(textIn, "windows", catalog()), [{ type: "focusRow", id: "local.trim" }]);
  const r0 = s.revision;
  s = run(s, [{ type: "type", query: "去" }, k("Enter")]);
  assert.equal(s.revision, r0 + 1);
  assert.deepEqual(s.launched, [], "old row focus is gone");
  s = run(s, [{ type: "focusRow", id: "local.trim" }, { type: "deps", missing: {} }, k("Enter")]);
  assert.deepEqual(s.launched, [], "a dependency refresh also clears it");
  s = run(s, [{ type: "focusRow", id: "local.trim" }, k("Enter")]);
  assert.equal(s.launched.length, 1);
  assert.deepEqual({ ...s.launched[0], checks: undefined }, { id: "local.trim", version: "1.0.0", install: "i-trim", revision: s.revision, next: "start", checks: undefined });
});

test("the input method owns composition keys and their key-ups", () => {
  let s = run(selector(textIn, "windows", catalog()), [{ type: "focusRow", id: "local.trim" }, { type: "compositionStart" }, k("Enter"), { type: "compositionEnd", text: "去" }]);
  // The commit Enter's key-up and auto-repeat belong to the input method too.
  s = run(s, [k("Enter", { up: true }), { type: "focusRow", id: "local.trim" }, k("Enter")]);
  assert.equal(s.launched.length, 1, "a fresh Enter acts");
  let e = run(selector(textIn, "windows", catalog()), [{ type: "compositionStart" }, k("Escape"), { type: "compositionEnd", text: "" }, k("Escape", { up: true })]);
  assert.equal(e.open, true, "Esc during composition did not close the window");
  e = run(e, [k("Escape")]);
  assert.equal(e.open, false);
});

test("choosing a script never confirms a send or high trust; checks say where things go", () => {
  const s = run(selector(textIn, "windows", catalog()), [
    { type: "focusRow", id: "me.toolcheck" }, k("Enter"), { type: "focusRow", id: "example.translate" }, k("Enter"),
  ]);
  assert.deepEqual(s.launched.map((l) => l.next), ["trustPreview", "grantPage"]);
  assert.deepEqual(s.launched[0].checks, ["此脚本可启动外部程序，运行前需要你核对并信任", "在面板中显示结果", "本次运行会将选中内容保存到历史"]);
  assert.deepEqual(checks(catalog()[2], { summary: "", kind: "text", origin: "history" }), ["使用翻译服务处理文本", "替换原选区", "沿用历史原文"]);
  const mail = { ...catalog()[3], configured: true };
  const m = run(selector(textIn, "windows", [mail]), [{ type: "focusRow", id: "example.mail" }, k("Enter")]);
  assert.equal(m.launched[0].next, "startThenPreviewEachSend");
  assert.deepEqual(checks(mail, { summary: "", kind: "text", origin: "temporary" }), ["发送前会预览本次邮件", "预览本次发送", "仅本次使用，不保存"]);
});

test("Esc closes layer by layer", () => {
  let s = run(selector(textIn, "windows", catalog()), [{ type: "toggleUnavailable" }, { type: "focusRow", id: "local.trim" }, k("ArrowRight")]);
  assert.equal(s.expanded, catalog()[0].install, "the expanded row is an install, not a script id");
  assert.match(renderSelector(s), /class="cs-detail"/);
  s = run(s, [k("Escape")]);
  assert.deepEqual([s.expanded, s.showUnavailable, s.open], [null, true, true]);
  s = run(s, [k("Escape")]);
  assert.deepEqual([s.showUnavailable, s.open], [false, true]);
  s = run(s, [k("Escape")]);
  assert.equal(s.open, false);
  assert.equal(renderSelector(s), "");
  assert.deepEqual(run(s, [{ type: "focusRow", id: "local.trim" }, k("Enter")]).launched, [], "a closed window takes nothing");
});

test("a dependency that goes missing takes the row out of reach", () => {
  const s = run(selector(textIn, "windows", catalog()), [{ type: "focusRow", id: "local.compare" }, { type: "deps", missing: { "local.compare": ["运行库"] } }, { type: "focusRow", id: "local.compare" }, k("Enter")]);
  assert.deepEqual(s.launched, []);
  assert.deepEqual(rows(s).unavailable.find((r) => r.script.id === "local.compare")?.reasons, ["缺少依赖：运行库"]);
});

test("the selector markup holds the summary but no input text", () => {
  const html = renderSelector(selector({ summary: "已选中文本 · 6 字", kind: "text", origin: "selection" }, "windows", catalog()));
  assert.match(html, /role="dialog" aria-modal="true" aria-label="选择脚本 · 已选中文本 · 6 字"/);
  assert.match(html, /role="searchbox"/);
  assert.ok(!/<script/i.test(html));
});

test("up and down move through visible rows; up from the first returns to search", () => {
  let s = run(selector(textIn, "windows", catalog()), [k("ArrowDown"), k("ArrowDown")]);
  assert.equal(s.focused?.id, "local.compare");
  s = run(s, [k("ArrowUp"), k("ArrowUp")]);
  assert.equal(s.focused, null);
  s = run(s, [k("ArrowDown"), k("ArrowDown"), k("Enter")]);
  assert.deepEqual(s.launched.map((l) => l.id), ["local.compare"]);
  // Past the last usable row only when the unavailable section is open, and Enter still does nothing there.
  let u = run(selector(textIn, "windows", catalog()), [k("ArrowDown"), k("ArrowDown"), k("ArrowDown"), k("ArrowDown"), k("ArrowDown")]);
  assert.equal(u.focused?.id, "me.toolcheck", "stops at the last usable row");
  u = run(u, [{ type: "toggleUnavailable" }, k("ArrowDown"), k("Enter")]);
  assert.deepEqual([u.focused?.id, u.launched], ["example.mail", []]);
  // Typing resets: the next ArrowDown starts from the top of the new list.
  u = run(u, [{ type: "type", query: "大小写" }, k("ArrowDown")]);
  assert.equal(u.focused?.id, "local.compare");
});

test("two installs of one script id stay two rows: keys reach both and Enter launches the focused install", () => {
  const [trim, compare] = catalog();
  const copy = { ...trim, install: "i-trim-local", source: "私人导入" };
  let s = selector(textIn, "macos", [trim, copy, compare]);
  s = run(s, [k("ArrowDown"), k("ArrowDown"), k("ArrowDown")]);
  assert.equal(s.focused?.install, "i-compare", "rows after the shared id are reachable");
  s = run(s, [k("ArrowUp")]);
  assert.equal(s.focused?.install, "i-trim-local", "the second install of the shared id is reachable");
  s = run(s, [k("Enter")]);
  assert.deepEqual(s.launched.map((x) => x.install), ["i-trim-local"], "the install the user focused, not the first with that id");
  const html = renderSelector(s);
  assert.match(html, /id="row-local.trim--i-trim" /);
  assert.match(html, /id="row-local.trim--i-trim-local" aria-selected="true"/);
  assert.match(html, /aria-activedescendant="row-local.trim--i-trim-local"/);
  const one = run(selector(textIn, "macos", [trim]), [{ type: "focusRow", id: "local.trim", install: "i-trim" }]);
  assert.match(renderSelector(one), /id="row-local.trim" aria-selected="true"/, "a unique id keeps its plain row id");
});
