// @ts-check
// P24-02 / P24-07: before anything is handed over, each confirmation view answers three
// questions in plain Chinese: what will be processed (the shown input and its categories in
// words), who gets it (service or recipients and account) and how to back out (a safe button
// that has focus). No category code, operation id or secret value ever reaches the page.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { shell, reduce, view } from "../src/shell.js";
import { grantPage, sendPreview, scopeWords, opWords, reduce as act } from "../src/actions.js";
import { renderDialog } from "../src/render-actions.js";

const CAT = JSON.parse(readFileSync(new URL("./fixtures/catalog.json", import.meta.url), "utf8")).signed;
const k = (/** @type {string} */ key, shift = false) => ({ type: "key", key, shift });
const SECRETS = ["synthetic-token", "synthetic-account-secret", "token=", "password"];
const CODES = /\b(text|original|fileNameAttrs|fileContent|serviceResult|process\.translate|mail\.send|toolOutput)\b/;

test("X-P24-1: the shell's grant page names action, purpose, categories, input and service in words", () => {
  let s = shell({ catalog: CAT });
  for (const e of [k("F6"), k("Enter"), { type: "text", value: "译成" }, k("ArrowDown"), k("Enter")]) s = reduce(s, /** @type {any} */ (e));
  assert.equal(s.stage, "gate");
  const html = /** @type {string} */ (view(s).match(/<section role="alertdialog" aria-label="在线处理授权">.*?<\/section>/s)?.[0]);
  assert.match(html, /允许把已选中文本 · 6 字交给 translate\.demo？/);
  assert.match(html, /<p>动作：翻译<\/p>/);
  assert.match(html, /<p>用途：译成英文<\/p>/);
  assert.match(html, /<p>内容类别：选中的原文<\/p>/);
  assert.match(html, /提供方可能留存/);
  const text = html.replace(/<[^>]*>/g, " ");
  assert.doesNotMatch(text, CODES, "no category code or operation id");
  for (const x of SECRETS) assert.ok(!html.includes(x), x);
  assert.match(html, /id="act-deny" autofocus data-focused="true"/, "the safe answer has focus");
});

test("every known scope and operation has words; an unknown one stops the page", () => {
  for (const [op, w] of [["process.translate", "翻译"], ["mail.send", "发送邮件"], ["document.toPdf", "合成 PDF"], ["local.exec", "启动外部程序"]]) assert.equal(opWords(op), w);
  assert.throws(() => opWords("net.fetch"), /unknown op/);
  assert.throws(() => grantPage({ service: "x.demo", types: [], shown: "a", canRemember: true, op: "net.fetch" }), /unknown op/);
  assert.throws(() => scopeWords(["password"]), /unknown scope/);
});

test("temporary input can only be allowed once, and Escape refuses", () => {
  const g = grantPage({ service: "translate.demo", op: "process.translate", purpose: "译成英文", types: scopeWords(["original"]), shown: "临时文字 · 4 字", canRemember: false });
  const html = renderDialog(g);
  assert.match(html, /这是临时输入，只能允许本次/);
  assert.ok(!html.includes("记住此范围"));
  assert.equal(act(g, { type: "key", key: "Escape" }).decision?.id, "deny");
});

test("the send preview answers what, to whom, from which account, and that it cannot be recalled", () => {
  const p = sendPreview({ to: ["a@example.invalid"], cc: ["b@example.invalid"], bcc: ["c@example.invalid"], subject: "周报", body: "正文", attachments: ["a.txt"], account: "合成邮箱" });
  const html = renderDialog(p);
  for (const re of [/将通过 合成邮箱 发送这封邮件/, /收件人（1）：a@example\.invalid/, /抄送（1）/, /密送（1）/, /主题：周报/, /附件：a\.txt/, /确认后发送，无法撤回/])
    assert.match(html, re);
  assert.match(html, /id="act-back" autofocus/, "返回 has focus");
  for (const x of SECRETS) assert.ok(!html.includes(x), x);
  const once = act(act(p, { type: "click", id: "confirm" }), { type: "click", id: "confirm" });
  assert.equal(once.data.deliveries, 1, "a second click delivers nothing more");
});
