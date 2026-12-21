// @ts-check
// P11-01/02: the parameter form's own rules.
import { test } from "node:test";
import assert from "node:assert/strict";
import { form, reduce, focusedId } from "../src/ask.js";
import { renderForm } from "../src/render-panel.js";

const F = () => form("参数", [{ key: "name", label: "名称", type: "text", required: true }, { key: "n", label: "数量", type: "number" },
  { key: "pick", label: "方式", type: "choice", options: ["甲", "乙"] }, { key: "ok", label: "确认", type: "boolean" }]);
const k = (/** @type {string} */ key, shift = false) => ({ type: /** @type {const} */ ("key"), key, shift });

test("first focus is the first field; Tab walks fields, 取消, 提交 and wraps", () => {
  let f = F();
  const seen = [focusedId(f)];
  for (let i = 0; i < 6; i++) { f = reduce(f, k("Tab")); seen.push(focusedId(f)); }
  assert.deepEqual(seen, ["name", "n", "pick", "ok", "cancel", "submit", "name"]);
  assert.equal(focusedId(reduce(F(), k("Tab", true))), "submit");
});

test("a required field left empty keeps the form open and takes focus there", () => {
  let f = reduce(F(), { type: "click", id: "submit" });
  assert.equal(f.outcome, null);
  assert.equal(focusedId(f), "name");
  assert.deepEqual(f.errors, { name: "请填写名称" });
  assert.match(renderForm("r", f), /aria-invalid="true"[^>]*aria-describedby="ask-r-name-err"/);
  assert.match(renderForm("r", f), /role="alert">请填写名称/);
  f = reduce(f, { type: "input", key: "name", value: "合成" });
  assert.deepEqual(f.errors, {});
  f = reduce(reduce(f, { type: "input", key: "n", value: "x" }), { type: "click", id: "submit" });
  assert.equal(focusedId(f), "n", "a number field rejects text");
  f = reduce(reduce(f, { type: "input", key: "n", value: "3" }), { type: "click", id: "submit" });
  assert.deepEqual(f.outcome, { submitted: { name: "合成", n: 3, pick: null, ok: false } });
});

test("Enter in a field never submits; Esc cancels; nothing counts after the answer", () => {
  let f = reduce(F(), { type: "input", key: "name", value: "a" });
  for (let i = 0; i < 4; i++) f = reduce(f, k("Enter"));
  assert.equal(focusedId(f), "submit");
  assert.equal(f.outcome, null);
  f = reduce(f, k("Enter"));
  assert.ok(f.outcome && "submitted" in f.outcome);
  assert.deepEqual(reduce(f, k("Escape")).outcome, f.outcome);
  assert.deepEqual(reduce(F(), k("Escape")).outcome, { cancelled: true });
});

test("the input method owns Enter and Esc while composing", () => {
  let f = reduce(F(), { type: "compositionStart" });
  f = reduce(reduce(f, k("Enter")), k("Escape"));
  assert.equal(f.outcome, null);
  assert.equal(focusedId(f), "name");
  f = reduce(f, { type: "compositionEnd", key: "name", text: "中文" });
  assert.equal(f.values.name, "中文");
});

test("choices move with the arrows and only take listed options; labels stay text", () => {
  let f = reduce(reduce(F(), k("Tab")), k("Tab"));
  f = reduce(f, k("ArrowDown"));
  assert.equal(f.values.pick, "甲");
  assert.equal(reduce(f, { type: "input", key: "pick", value: "丙" }).values.pick, "甲");
  const evil = form("<b>x</b>", [{ key: "a", label: "<img src=x onerror=alert(1)>", type: "text" }]);
  assert.doesNotMatch(renderForm("r", evil), /<img|<b>/);
  assert.throws(() => form("x", []));
  assert.throws(() => form("x", [{ key: "a", label: "a", type: "choice" }]));
});
