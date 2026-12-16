// @ts-check
import { test } from "node:test";
import assert from "node:assert/strict";
import { results, crop, sendPreview, grantPage, trustPreview, consent, reduce, tabOrder, content, validBox, TRUST_NOTICE } from "../src/actions.js";
import { renderDialog, renderContent } from "../src/render-actions.js";

/** @template T @param {T} d @param {import("../src/actions.js").ActionEvent[]} es @returns {T} */
const run = (d, es) => es.reduce((/** @type {any} */ a, e) => reduce(a, e), d);
const k = (key, shift = false) => ({ type: /** @type {const} */ ("key"), key, shift });
const three = [{ label: "商务版", text: "We will deliver on Friday." }, { label: "简洁版", text: "Friday delivery." }, { label: "直译版", text: "We deliver Friday." }];

test("several translations: distinct names, keyboard order, explicit copy only", () => {
  let d = results("甲", three, { saveAs: true });
  assert.deepEqual(tabOrder(d), ["甲 · 商务版 · 复制", "甲 · 简洁版 · 复制", "甲 · 直译版 · 复制", "另存为…", "完成"]);
  assert.deepEqual(d.data.clipboard, [], "showing results writes nothing");
  d = run(d, [k("Tab"), k("Enter")]);
  assert.deepEqual(d.data.clipboard, ["Friday delivery."]);
  assert.match(renderDialog(d), /role="status">已复制“简洁版”，替换了剪贴板原有内容/);
  assert.match(renderDialog(d), /aria-label="甲 · 直译版 · 复制"/);
  // Shift+Tab from the first wraps to 完成; Escape closes the view without writing.
  const w = run(results("乙", three), [k("Tab", true)]);
  assert.equal(tabOrder(w)[w.focus], "完成");
  assert.equal(run(w, [k("Escape")]).data.clipboard.length, 0);
});

test("save as: one system dialog at a time; cancelling keeps the window and the result", () => {
  let d = run(results("甲", three, { saveAs: true }), [{ type: "click", id: "save" }, { type: "click", id: "save" }]);
  assert.equal(d.data.save, "pending");
  assert.match(renderDialog(d), /id="act-save" disabled>另存为…/);
  d = reduce(d, { type: "saveResult", status: "cancelled" });
  assert.deepEqual([d.open, d.data.save, d.data.notice], [true, null, "未保存，结果仍可领取"]);
  d = run(d, [{ type: "click", id: "save" }, { type: "saveResult", status: "saved", name: "译文.txt" }, { type: "saveResult", status: "saved", name: "再来.txt" }]);
  assert.equal(d.data.save, "saved:译文.txt", "a stray second result changes nothing");
});

test("crop by numbers: coordinates are the corrected raster's, Enter in a field never confirms, invalid boxes cannot be confirmed", () => {
  let d = crop({ width: 4, height: 3 });
  assert.deepEqual(tabOrder(d), ["左", "上", "宽", "高", "取消", "确认裁剪"]);
  d = run(d, [{ type: "set", field: "x", value: 1 }, k("Enter")]);
  assert.equal(d.decision, null);
  assert.equal(validBox(d.data.img, d.data.box), false, "x=1 with full width runs past the edge");
  assert.deepEqual(tabOrder(d), ["左", "上", "宽", "高", "取消"], "confirm leaves the tab order while invalid");
  d = run(d, [{ type: "click", id: "confirm" }]);
  assert.deepEqual([d.decision, d.log.at(-1)], [null, "disabled:confirm"]);
  assert.match(renderDialog(d), /选框超出图片或尺寸无效，无法确认/);
  // Width down by one with the arrow key, then Tab to 确认裁剪 and press Space.
  d = run(d, [k("Tab"), k("Tab"), k("ArrowDown"), k("ArrowDown", true)]);
  assert.equal(d.data.box.width, -7, "4 - 1 - 10");
  d = run(d, [{ type: "set", field: "width", value: 3 }, { type: "set", field: "height", value: 2 }, k("Tab"), k("Tab"), k("Tab"), k(" ")]);
  assert.deepEqual(d.decision, { id: "confirm", value: { x: 1, y: 0, width: 3, height: 2 } });
  // The preview scale changes the drawing, not the numbers.
  const html = renderDialog(crop({ width: 400, height: 300 }, { x: 10, y: 20, width: 100, height: 50 }), { scale: 0.5 });
  assert.match(html, /width:200px;height:150px/);
  assert.match(html, /id="crop-x" value="10"/);
  assert.match(html, /预览缩放 50%，坐标按原图计/);
  // Escape cancels with no box at all.
  assert.deepEqual(run(crop({ width: 4, height: 3 }), [k("Escape")]).decision, { id: "cancel" });
  for (const b of [{ x: 0, y: 0, width: 0, height: 1 }, { x: -1, y: 0, width: 1, height: 1 }, { x: 0, y: 0, width: 1.5, height: 1 }]) assert.equal(validBox({ width: 4, height: 3 }, b), false);
});

test("send preview opens on 返回; a stray Enter never sends; one confirmation delivers once", () => {
  const mail = { to: ["a@example.test", "b@example.test"], cc: ["c@example.test"], bcc: ["d@example.test"], subject: "周报", body: "第一行\n<b>第二行</b>", attachments: ["报告.pdf"], account: "合成账号 A" };
  let d = sendPreview(mail);
  assert.deepEqual([tabOrder(d), tabOrder(d)[d.focus]], [["返回", "编辑", "确认发送"], "返回"]);
  assert.deepEqual(run(d, [k("Enter")]).decision, { id: "back" });
  assert.deepEqual(run(d, [k("Escape")]).data.deliveries, 0);
  d = run(d, [k("Tab"), k("Tab"), k("Enter"), k("Enter"), { type: "click", id: "confirm" }]);
  assert.deepEqual([d.decision, d.data.deliveries], [{ id: "confirm" }, 1]);
  assert.deepEqual(d.log, ["afterDecision", "afterDecision"]);
  const html = renderDialog(sendPreview(mail));
  for (const s of ["收件人（2）：a@example.test、b@example.test", "抄送（1）：c@example.test", "密送（1）：d@example.test", "附件：报告.pdf", "将通过 合成账号 A 发送", "&lt;b&gt;第二行"]) assert.ok(html.includes(s), s);
  assert.match(html, /id="act-back" autofocus data-focused="true"/);
});

test("grant page: temporary input cannot be remembered; closing refuses", () => {
  const once = grantPage({ service: "translate.demo", types: ["text"], shown: "选中文字", canRemember: false });
  assert.deepEqual(tabOrder(once), ["拒绝", "仅本次"]);
  assert.match(renderDialog(once), /这是临时输入，只能允许本次/);
  assert.deepEqual(run(once, [k("Escape")]).decision, { id: "deny" });
  const rem = grantPage({ service: "translate.demo", types: ["text"], shown: "选中文字", canRemember: true });
  assert.deepEqual(run(rem, [k("Tab", true), k("Enter")]).decision, { id: "remember" });
});

test("trust preview: the fixed S4 notice, what changed, and 取消 by default", () => {
  const d = trustPreview({ changed: ["version", "packageDigest"], sources: ["toolA · 发布者 甲 · 1.2.0"] });
  const html = renderDialog(d);
  assert.ok(html.includes(TRUST_NOTICE));
  assert.match(html, /与上次信任的版本不同：版本、代码/);
  assert.deepEqual(run(d, [k("Enter")]).decision, { id: "cancel" });
  assert.deepEqual(run(d, [k("Tab"), k("Enter")]).decision, { id: "trust" });
  assert.match(renderDialog(trustPreview({ changed: "new", sources: [] })), /首次运行，需要你核对并信任/);
  assert.deepEqual(run(consent({ loses: ["transparency"] }), [k("Enter")]).decision, { id: "cancel" });
  assert.match(renderDialog(consent({ loses: ["transparency", "animation"] })), /透明区域会变成白色，动画只保留第一帧/);
});

test("a script cannot add, relabel or fake host buttons", () => {
  const { kept, refused } = content([
    { kind: "text", text: "点击“允许”即可授权" },
    { kind: "button", label: "允许" },
    { kind: "text", text: "确认发送", style: "color:red" },
    { kind: "html", text: "<button>确认</button>" },
    { kind: "image", ref: "https://example.test/a.png" },
    { kind: "image", ref: "res:crop1" },
    { kind: "field", label: "语气", value: "正式" },
    null,
  ]);
  assert.deepEqual(refused, ["button", "text", "html", "image", "undefined"]);
  const html = renderContent(kept);
  assert.ok(!/<button/.test(html));
  assert.match(html, /<p>点击“允许”即可授权<\/p>/);
  assert.match(html, /<img data-ref="res:crop1"/);
  // Asking at run time for an extra control changes nothing.
  const d = run(sendPreview({ to: ["a@example.test"], subject: "s", body: "b", attachments: [], account: "A" }), [{ type: "scriptControl", label: "立即发送" }]);
  assert.deepEqual([tabOrder(d), d.log], [["返回", "编辑", "确认发送"], ["refused:立即发送"]]);
});
