// @ts-check
/**
 * P32: "常用动作" in the settings page. Hidden for a script with no switch or choice; the editor
 * offers switches and choices only, each with 未设置; false and "not set" stay apart; the
 * values a run will use are shown with their source; a preset marked "需要检查" cannot be
 * chosen; deleting one shows that nothing else goes; a stale window is told to read again.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { presetsPage, reduce, effective } from "../src/presets.js";
import { renderPresets } from "../src/render-personal.js";

const FIELDS = [
  { key: "trimLines", label: "去掉每行首尾空白", type: "boolean", default: true },
  { key: "keepIndent", label: "保留行首缩进", type: "boolean", default: false },
  { key: "collapseBlank", label: "合并连续空行", type: "boolean", default: true },
  { key: "bullet", label: "项目符号", type: "choice", options: ["none", "dash"], default: "none" },
  { key: "heading", label: "标题行（可空）", type: "text", default: "" },
];
const page = (/** @type {any} */ o = {}) => presetsPage({ install: "i-tidy", script: "文本整理", fields: FIELDS, saved: { heading: "" }, on: true, ...o });
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);

test("hidden when off or when the script has nothing to save", () => {
  assert.equal(renderPresets(page({ on: false })), "");
  assert.equal(renderPresets(page({ fields: [{ key: "heading", label: "标题", type: "text" }] })), "");
  assert.match(renderPresets(page()), /另存为常用动作/);
});

test("the editor offers switches and choices only, three-state", () => {
  const s = run(page(), [{ type: "open", mode: "new" }]);
  const html = renderPresets(s);
  assert.match(html, /未设置（用脚本设置）/);
  assert.doesNotMatch(html, /pp-f-heading/, "text is never offered");
  const t = run(s, [{ type: "set", key: "heading", value: "周会" }]);
  assert.deepEqual(t.editor?.values, {}, "a text value cannot get in");
});

test("create two presets, false stays a value, unset stays absent", () => {
  let s = run(page(), [{ type: "open", mode: "new" }, { type: "name", value: "会议纪要" }, { type: "set", key: "bullet", value: "dash" }, { type: "set", key: "keepIndent", value: false }, { type: "save" }]);
  s = run(s, [{ type: "open", mode: "new" }, { type: "name", value: "保留代码缩进" }, { type: "set", key: "keepIndent", value: true }, { type: "set", key: "collapseBlank", value: false }, { type: "save" }]);
  assert.deepEqual(s.presets.map((p) => p.name), ["会议纪要", "保留代码缩进"]);
  assert.deepEqual(s.presets[0].overrides, { bullet: "dash", keepIndent: false });
  assert.ok(!("trimLines" in s.presets[0].overrides));
  // Rename the second to "代码"; a duplicate name is refused.
  s = run(s, [{ type: "open", mode: "rename", id: 2 }, { type: "name", value: "代码" }, { type: "save" }]);
  assert.equal(s.presets[1].name, "代码");
  const dup = run(s, [{ type: "open", mode: "new" }, { type: "name", value: "代码" }, { type: "save" }]);
  assert.equal(dup.editor?.error, "已有同名常用动作");
  const long = run(s, [{ type: "open", mode: "new" }, { type: "name", value: "长".repeat(41) }, { type: "save" }]);
  assert.equal(long.editor?.error, "名称最多 40 个字");
});

test("what a run uses, with sources; choosing a preset that needs checking is refused", () => {
  let s = run(page(), [{ type: "open", mode: "new" }, { type: "name", value: "会议纪要" }, { type: "set", key: "bullet", value: "dash" }, { type: "save" }]);
  const eff = effective(s, s.presets[0]);
  assert.deepEqual(eff.map((r) => [r.key, r.source]), [["trimLines", "默认"], ["keepIndent", "默认"], ["collapseBlank", "默认"], ["bullet", "常用动作"], ["heading", "脚本设置"]]);
  s = run(s, [{ type: "choose", id: 1 }]);
  assert.match(renderPresets(s), /使用“会议纪要”时/);
  s = run(s, [{ type: "hostVersion", marks: [{ id: 1, reasons: ["bullet：新版本不再提供选项 dash"] }] }, { type: "choose", id: 1 }]);
  assert.match(s.notice ?? "", /需要检查：bullet：新版本不再提供选项 dash/);
  assert.match(renderPresets(s), /disabled/);
});

test("delete shows that only this preset goes; a stale editor is told to read again", () => {
  let s = run(page(), [{ type: "open", mode: "new" }, { type: "name", value: "A" }, { type: "save" }, { type: "open", mode: "new" }, { type: "name", value: "B" }, { type: "save" }]);
  s = run(s, [{ type: "delete", id: 1 }]);
  assert.match(renderPresets(s), /只删除常用动作“A”。脚本、它的设置、历史和其他常用动作（B）都保留/);
  s = run(s, [{ type: "confirmDelete" }]);
  assert.deepEqual(s.presets.map((p) => p.name), ["B"]);
  const opened = run(s, [{ type: "open", mode: "edit", id: 2 }]);
  const elsewhere = run(opened, [{ type: "restore", id: 2 }]); // another window saved first
  const stale = run(elsewhere, [{ type: "set", key: "bullet", value: "dash" }, { type: "save" }]);
  assert.equal(stale.editor?.error, "常用动作已在别处修改，请重新打开");
});
