// P48: copying from a result window follows the existing explicit-copy rule; a temporary
// window (D32) first asks for consent and never sends the text back into vPaste history.
import { test } from "node:test";
import assert from "node:assert/strict";
import * as D from "../src/derived.js";
import { renderResultWindow } from "../src/render-personal.js";

test("a temporary window asks first, writes nothing until the user agrees", () => {
  let w = D.resultWindow({ id: "w", text: "结果", temporary: true, tools: [] });
  w = D.reduce(w, { type: "copy" });
  assert.equal(w.outbound.length, 0);
  assert.equal(w.askCopy, true);
  const html = renderResultWindow(w);
  assert.match(html, /role="alertdialog"/);
  assert.match(html, /系统剪贴板历史、云剪贴板和其他应用可能取得/);
  assert.match(html, /不会进入 vPaste 历史/);
  const no = D.reduce(w, { type: "copyCancel" });
  assert.equal(no.outbound.length, 0);
  assert.equal(no.askCopy, false);
  w = D.reduce(w, { type: "copy", consent: true });
  assert.deepEqual(w.outbound, [{ copy: true, consent: true }]);
  assert.match(w.notice, /不会进入 vPaste 历史/);
});

test("a normal window copies at once with the existing wording", () => {
  let w = D.resultWindow({ id: "w", text: "结果", tools: [] });
  w = D.reduce(w, { type: "copy" });
  assert.deepEqual(w.outbound, [{ copy: true, consent: false }]);
  assert.equal(w.notice, "已复制当前结果（会替换系统剪贴板）");
  assert.doesNotMatch(renderResultWindow(w), /alertdialog/);
});

test("closing a temporary window keeps nothing to recover", () => {
  let w = D.resultWindow({ id: "w", text: "临时内容", temporary: true, tools: [] });
  w = D.reduce(w, { type: "edit", text: "改过" });
  w = D.reduce(w, { type: "close" });
  assert.equal(w.closed, true);
  assert.deepEqual(w.revs, [""]);
  assert.deepEqual(w.steps, []);
});
