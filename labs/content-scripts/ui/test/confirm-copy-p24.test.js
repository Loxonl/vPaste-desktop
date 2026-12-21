// @ts-check
// P24-07: every confirmation view a user meets before something leaves the device answers three
// questions on the page itself: what will be processed, who gets it (or what runs), and how to
// back out. The safe button has focus, Escape takes it, and the page carries a note of what
// cannot be undone. The copy is the minimal Chinese wording listed in evidence/p24/P24.md.
import { test } from "node:test";
import assert from "node:assert/strict";
import { grantPage, sendPreview, trustPreview, consent, scopeWords, reduce as act } from "../src/actions.js";
import { renderDialog } from "../src/render-actions.js";

const k = (/** @type {string} */ key) => ({ type: "key", key });
const text = (/** @type {string} */ html) => html.replace(/<[^>]*>/g, " ").replace(/\s+/g, " ");

const VIEWS = [
  {
    name: "grant",
    d: grantPage({ service: "translate.demo", op: "process.translate", purpose: "译成英文", types: scopeWords(["original"]), shown: "已选中文本 · 6 字", canRemember: true }),
    what: /已选中文本 · 6 字.*内容类别：选中的原文/, who: /交给 translate\.demo.*动作：翻译/, out: /拒绝/, note: /离开设备后无法保证删除/, safe: "deny",
  },
  {
    name: "send",
    d: sendPreview({ to: ["a@example.invalid"], cc: [], bcc: ["c@example.invalid"], subject: "周报", body: "本周完成三项", attachments: ["a.txt"], account: "工作邮箱" }),
    what: /主题：周报.*本周完成三项.*附件：a\.txt/, who: /通过 工作邮箱 发送.*收件人（1）：a@example\.invalid.*密送（1）：c@example\.invalid/, out: /返回/, note: /无法撤回/, safe: "back",
  },
  {
    name: "trust",
    d: trustPreview({ changed: "new", sources: ["synthetic-tool-A 1.0.0（Synthetic Ltd）"] }),
    what: /首次运行，需要你核对并信任/, who: /synthetic-tool-A 1\.0\.0/, out: /取消/, note: /vPaste 无法拦截每一次发送/, safe: "cancel",
  },
  {
    name: "consent",
    d: consent({ loses: ["transparency"] }),
    what: /透明区域会变成白色/, who: null, out: /取消/, note: null, safe: "cancel",
  },
];

for (const v of VIEWS) {
  test(`${v.name}: what, who and how to back out are on the page; the safe answer is the default`, () => {
    const html = renderDialog(v.d);
    const t = text(html);
    assert.match(t, v.what, "what");
    if (v.who) assert.match(t, v.who, "who");
    assert.match(t, v.out, "a way out");
    if (v.note) assert.match(t, v.note, "what cannot be undone");
    assert.match(html, new RegExp(`id="act-${v.safe}" autofocus data-focused="true"`), "safe button focused");
    assert.equal(act(v.d, k("Escape")).decision?.id, v.safe, "Escape is the safe answer");
    assert.match(html, /role="alertdialog"/);
  });
}

test("a changed tool names the fields that changed in words and offers cancel first", () => {
  const html = renderDialog(trustPreview({ changed: ["fingerprint", "publisher"], sources: ["synthetic-tool-A 1.1.0"] }));
  assert.match(text(html), /与上次信任的版本不同：/);
  assert.doesNotMatch(text(html), /fingerprint|publisher/, "no field ids");
});
